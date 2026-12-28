# TODO v2: Phase 2 — Remote-Controlled LED Controller (Checkpoint)

> **Status:** Design finalized — all Phase 2 review items settled (only `rustls` crypto-provider build spike remains at implementation time). Ready for implementation.  
> **Baseline:** Phase 1 committed at `98f7374` (`framebuffer`, `filler`, `sequencer`, `config`, `renderer/sim`, `renderer/rpi5_ws28xx`, `rustyled.example.toml`).  
> **Terminology:** See [Glossary](glossary.md) for acronyms (`AEAD`, `DDP`, `mTLS`, `OTLP`, `RS(k, m)`, `SSE`, etc.) and links to canonical specs.

---

## 1. Goal

Turn `rustyled` into a **network-controlled LED controller** so the Raspberry Pi 5 (or a local `sim` instance for desktop testing) runs as a daemon accepting:

- **Control plane:** Device setup/negotiation, lease management, reset/init, clear, self-test, capabilities, and state reporting.
- **Telemetry plane:** **SSE (`GET /api/v1/telemetry`)** over the same mTLS channel pushing periodic stream-health & backpressure stats (~2 Hz + immediate overrun/loss/underrun alerts — **no auth-failure events**), plus snapshot counters on `GET /api/v1/state`.
- **Observability plane:** Dedicated **`TelemetryHub`** + structured logging (**`tracing`**) feeding both **Prometheus `GET /metrics`** (pull, zero heavy deps) and optional **OTLP/HTTP export** for **metrics + logs** (push to an OpenTelemetry Collector → **Grafana / Prometheus / Loki** / retention backend), where operator metrics and security logs — including `rejected_auth_packets` and mTLS errors — belong.
- **Data plane:** High-rate pixel frame streaming from a remote client, buffered and rendered at the negotiated frame rate.

### Key Phase 1 Readiness Check

- `FrameBuffer` ([`src/framebuffer.rs`](../src/framebuffer.rs)) is **already** hardware-agnostic (row-major `Vec<Rgb>`). The SPI pulse-encoding buffer (`tx_buf`, 24 B/LED + reset bytes) is strictly isolated inside `SpiChannel` in [`src/renderer/rpi5_ws28xx.rs`](../src/renderer/rpi5_ws28xx.rs).
- **Row zig-zag / serpentine chaining is already implemented & unit-tested** via `WiringOrder::Serpentine` in [`MatrixMapper`](../src/framebuffer.rs) (row 0 goes left→right, row 1 reverses right→left so pixel `N` sits physically adjacent to `N-1`, row 2 goes left→right again — avoiding long `DIN` return cables). Works across `Horizontal`/`Vertical` scan axes, all 4 `Origin` corners, and multi-channel chaining.
- **v2 topology enhancement (controller-owned):** Support optional per-strip definitions (`[[hardware.strips]]` in controller's local `rustyled.toml`: `spi_device`, `leds`, `direction = "direct" | "reverse"`, plus uniform `scan`/`wiring`/`origin` fallback). Physical mapping moves strictly into **controller-owned read-only invariants** — remote clients stream a flat contiguous logical canvas and never know or care how strips are chained or reversed.
- No rewrite of Phase 1 core modules is needed — only extending `MatrixMapper` for optional per-strip entries, plus a wire-format codec, bounded queue, server daemon, and client `FrameRenderer` adapter.

---

## 2. Settled Design Decisions

| Topic | Decision | Rationale / Notes |
| :--- | :--- | :--- |
| **Control protocol** | **REST/HTTP (JSON)** under `/api/v1/...` | Standard, debuggable with `curl`, clean Rust story, zero `.proto` codegen overhead for Phase 2. |
| **API self-documentation** | **OpenAPI 3.1 (`utoipa`)** at `GET /api/v1/openapi.json` + optional **Swagger UI (`utoipa-swagger-ui`)** at `GET /docs` | Spec is generated directly from Rust handler/schema types so it never drifts from code. `GET /api/v1/openapi.json` is always available under `remote` (tiny, offline-safe, enables client codegen); Swagger UI HTML/JS assets sit behind an opt-in `swagger-ui` feature to avoid bloating constrained/offline builds (note: check vendored vs build-time asset fetch). |
| **Telemetry feedback** | **SSE (`GET /api/v1/telemetry`)** + snapshot on `GET /api/v1/state` | Pushes periodic stream-health stats (~2 Hz) + immediate alerts on overrun, packet loss, or underrun so the client can throttle. **No auth-failure events** on client SSE. |
| **Observability / retention** | **Separate `/metrics` port (`127.0.0.1:9108`, Prometheus)** + **`tracing` logs** + optional **OTLP/HTTP** (metrics + logs) | Unified `TelemetryHub` duplicates the same counters/gauges to SSE (real-time client feedback) and `/metrics`/OTLP; structured `tracing` logs emit JSON/text to stdout/`journald` and optionally push to the same OTEL Collector (→ Grafana / Prometheus / Loki, incl. `rejected_auth_packets` and mTLS errors). Port `:9108` avoids colliding with `node_exporter`'s default `:9100`. |
| **Data protocol** | **DDP (UDP `4048`)** behind a `FrameSource` trait | Only `5` packets/frame for `2,000` RGB LEDs (`6,000 B`) vs `12` universes for sACN; explicit `PUSH` flag; native support in xLights / WLED / FPP. |
| **UDP loss policy** | Configurable: **`apply-partial`** (default) \| **`drop-incomplete`** | DDP has no retransmission/replay (replay stalls real-time `20 ms` frames). `apply-partial` avoids stalls; `drop-incomplete` prevents tearing for diagnostics. |
| **Buffering & overrun** | Bounded ring buffer, **`depth = 3`**, **`drop-oldest`** | ~60 ms jitter cushion @ 50 Hz; always displays freshest frame for low latency. |
| **Hardware invariants vs. negotiation** | **Controller owns ALL physical topology & timing**; client negotiates stream params | Controller knows its attached strips, SPI channels, pixel counts, `direct`/`reverse` indexing, `scan`/`wiring`/`origin`, `color_order`, `bit_0`, `bit_1`, `reset_bytes`, `spi_hz`, `max_brightness`, `wire_time_us`, and `max_fps` — **all read-only** in `/capabilities` (configured in controller's local `rustyled.toml`). Client sees only a **contiguous logical canvas** (`width × height`) and negotiates `target_fps`, `brightness`, `buffer_depth`, `loss_policy`, `pixel_format`, and watchdog settings; invalid requests return `422`. |
| **Exclusive session & admin boundary** | Strict `409 Conflict` on `/api/v1/session` + **`/api/v1/admin/*`** path | Only one client can hold the active lease; `POST /api/v1/session` rejects if busy (`409` with active `session_id`), `GET /api/v1/session` queries status (never exposing the AEAD key), and `DELETE /api/v1/session` ends your own lease. Device/service management (`reset`, `clear`, `self-test`, force-terminate `DELETE /api/v1/admin/session/:id`) lives under `/api/v1/admin/*` — no RBAC yet, just a clean URL boundary for future permissions. |
| **Maintenance mode (output interlock)** | **Fail-safe gate** (`start_in_maintenance = true` on `rpi5-ws28xx`, `false` on `sim`) | Safety interlock isolating the renderer from physical outputs while working on wiring/power. When engaged, **no SPI DMA writes are sent** (MOSI stays idle LOW; `output_enabled: false`, `mode: "maintenance"`). Locally configurable at startup and toggled explicitly via `/api/v1/admin/maintenance/enable\|disable` (with `warn` audit log). `POST /api/v1/admin/reset` re-engages maintenance if `start_in_maintenance = true`. |
| **Hardware safety cap** | Local controller `max_brightness` (default `48` on `rpi5-ws28xx`, `255` on `sim`) | Remote clients cannot exceed local `rustyled.toml` safety cap. |
| **Playback mode (autonomous)** | **In-memory `PlaylistStore`** (future disk spillover) | Upload once, disconnect, and play back autonomously in **`sequential`** or **`shuffle`** order (`once \| N \| inf`). Supports both procedural step playlists (`< 1 KB`, infinite) and pre-rendered `RGB24` frame clips (guarded by `[server].max_playlist_bytes`, default `512 MiB`). Idle watchdog does **not** interrupt `playback`. |
| **Idle watchdog** | `idle_timeout_secs = 5.0`, `idle_action = "blank"` \| `"hold-then-blank"` (`idle_hold_secs = 10.0`) | Applies to live `streaming` mode only. Default **`"blank"`** actively transmits & latches `Rgb::BLACK` immediately on timeout. **`"hold-then-blank"`** rides out brief hiccups before actively blanking — no unbounded indefinite `"hold"` so a crashed client can never leave strips stuck at high power. Does **not** interrupt autonomous `playback`. |
| **Control/SSE security** | **Conditional: `control_security = "mtls"`** (default) \| **`"plain"`** | mTLS uses `rustls` (TLS 1.3, pure Rust, zero OpenSSL, static `musl`-safe). `"plain"` opt-in supports constrained controllers (e.g., future ESP32 targets) or isolated bench VLANs (with optional `api_token`). **Server-mandated:** if enabled on the controller, TLS listener rejects plain HTTP/missing certs and the client **cannot** downgrade. |
| **DDP UDP security** | **Conditional: `ddp_security = "aead"`** (default) \| **`"plain"`** | L4 `ChaCha20-Poly1305` envelope bootstrapped over `POST /api/v1/session` (`+32 B`/pkt, replay window). `< 10 µs`/frame on Cortex-A76 and ~`100–250 µs` on ESP32 (no hardware AES needed, no DTLS state machine). **Discoverable & server-mandated:** controller advertises supported/enabled cipher + parameters in `/capabilities`; when enabled, plain UDP packets are dropped and client **must** use it (no downgrade). |
| **Portability (future ESP32)** | Keep core protocol structs `no_std`-friendly | Keep `DdpHeader`, AEAD framing, `PixelFormat`, and `MatrixMapper` free of `tokio`/`axum`/`rustls` so a future ESP32 firmware can reuse the exact same wire format and security modes. |
| **Cargo feature isolation** | Optional feature **`remote`** | Standalone `sim` and `rpi5-ws28xx` builds stay minimal; `make rpi5-server` builds `rpi5-ws28xx,remote` (~3–5 MB static ARM64 binary). |
| **Phase 1 invariants** | All preserved | `default = ["sim"]`, `serde`/`toml` confined to [`src/config.rs`](../src/config.rs) (`serde_json` confined to `src/remote/`), zero `#[allow(dead_code)]`, `48/255` safe bench brightness. |

---

## 3. Architecture Overview

![Phase 2 Remote Controller Architecture Diagram](images/phase2-architecture.svg)

---

## 4. Protocol Comparison & UDP Loss Rationale

### DDP vs. sACN (`2,000` LEDs @ `50 Hz`, `6,000 B`/frame)

| Property | DDP (UDP `4048`) | sACN / E1.31 (UDP `5568`) |
| :--- | :--- | :--- |
| Header & max payload | `10 B` header, up to `1,440 B` (`480` RGB px) | Larger DMX/ACN header, `512 B` (`170` RGB px/universe) |
| Packets / frame (`2,000` LEDs) | **5 packets** (`4×1,440 + 240 B`) | 12 packets (12 universes) |
| Packets / frame (`144` LEDs) | **1 packet** (`432 B`) | 1 packet (`432 B`) |
| Frame boundary | Built-in `PUSH` flag + 32-bit byte offset | Optional `SYNC` packet |
| Sequence counter | 4-bit rolling (`1..=15`, `0` = unused) | 8-bit (`0..=255`) |

- **No replay in standard DDP:** Waiting for retransmission inside a `20 ms` frame budget (`15.31 ms` SPI wire time) causes worse visual stalls than moving on to the next frame.
- **Loss policies:**
  - `apply-partial` *(default)* — write chunks at offset, latch on `PUSH`; dropped packet leaves one stale slice for one tick (`20 ms`).
  - `drop-incomplete` — verify full `0..expected_bytes` coverage per `seq`; drop partial frame and hold previous frame (zero tearing).
- **Future research (out of scope for initial Phase 2):**
  - Pixel interpolation across missed sequences.
  - **FEC / erasure coding** (e.g., 1 XOR parity packet across 5 data packets recovers *any* single lost packet with `+20%` bandwidth / `~0.5 Mbps` and `< 5 µs` CPU on Cortex-A76; Reed-Solomon `k=5, m=2` recovers any 2 lost packets). Not part of standard DDP, so it would be a custom extension behind `FrameSource`.
  - Binary WebSocket `/stream` over mTLS TCP (guaranteed delivery, zero torn frames, tradeoff = head-of-line blocking on flaky Wi-Fi).

---

## 5. Conditional Security Model & AEAD Envelope

Both planes have independent, explicit security toggles so the same architecture scales from **Raspberry Pi 5** (full mTLS + AEAD) down to **ESP32-class MCUs** (optional plain HTTP / AEAD or plain DDP on an isolated VLAN / WireGuard):

| `control_security` | `ddp_security` | Use Case / Notes |
| :--- | :--- | :--- |
| **`"mtls"`** *(default)* | **`"aead"`** *(default)* | Standard RPi 5 deployment on shared LAN / Wi-Fi. Full mutual auth + encrypted/authenticated UDP. |
| `"mtls"` | `"plain"` | Authenticated control API + unmodified xLights/WLED/FPP senders (e.g., over WireGuard or isolated VLAN). |
| `"plain"` | `"plain"` | Constrained MCUs (ESP32) or local bench loopback. Client must opt in explicitly (**no silent downgrade**). |
| `"plain"` | `"aead"` | **ILLEGAL — rejected at startup** (session key would travel in plaintext over unencrypted HTTP; the control plane is strictly at least as protected as the data plane). |

**Discoverable & non-downgradable enforcement:**
- The controller's local config dictates **whether encryption is available, its parameters, and whether it is enabled**. All of these are published read-only in `GET /api/v1/capabilities`:

```json
"security": {
  "control": {
    "supported": ["mtls", "plain"],
    "enabled": true,
    "mode": "mtls",
    "tls_versions": ["1.3"]
  },
  "data": {
    "supported": ["aead", "plain"],
    "enabled": true,
    "mode": "aead",
    "cipher": "chacha20-poly1305",
    "nonce_bytes": 12,
    "tag_bytes": 16,
    "replay_window_bits": 64,
    "max_ddp_payload_bytes": 1400
  }
}
```

- **When enabled by the controller, the client *must* use it:** the client has zero discretion to negotiate or request a downgrade via `PUT /api/v1/config`. If the client lacks the required cipher or client credentials, it fails fast; plain HTTP/UDP is rejected on the wire by the controller.
- **When disabled by the controller (`enabled: false`):** the client still refuses to connect unless explicitly opted in (`--allow-insecure` / `[client].allow_insecure = true`), preventing accidental plaintext use against a misconfigured host.

### AEAD UDP Packet Envelope (`ddp_security = "aead"`)

Why an L4 `ChaCha20-Poly1305` wrapper is worth keeping (conditionally):
- On a shared LAN/Wi-Fi, unauthenticated UDP `4048` lets any host spoof/strobe 2,000 LEDs (high PSU draw + visual hazard).
- `ChaCha20-Poly1305` needs no hardware AES and avoids DTLS handshake complexity: **`< 10 µs`** per `6 KB` frame on Cortex-A76 and ~**`100–250 µs`** on a 240 MHz ESP32 (`< 1.5%` of a `20 ms` budget).

1. Client acquires session via `POST /api/v1/session` (over mTLS when `control_security = "mtls"`).
2. Controller generates a random 256-bit key + 4-byte nonce prefix (via `getrandom`), stores it on the active lease, and returns it inside the JSON response.
3. Each UDP datagram carries an encapsulated L4 envelope (keeping standard DDP untouched inside). **Both** data shards and (v3) `RS(k, m)` parity shards — plus the `4 B` inner framing header — sit **inside** the encrypted, authenticated ciphertext, so an attacker cannot inspect frame/shard metadata or inject forged parity bytes to poison FEC reconstruction:

![UDP 4048 Packet Formats — Plain DDP, v2 AEAD Envelope, and v3 AEAD + RS(k, m)](images/packet-format.svg)

- **Plain vs. encapsulated demux:** Standard DDP byte 0 always has version bits `0b01xxxxxx` (`0x40..=0x7F`), so starting the L4 envelope outside that range (e.g. `0xDF...` — **not** ASCII `'R'`/`0x52` which collides with `0x40..=0x7F`) distinguishes plain DDP from encapsulated packets cleanly in 1 byte.
  - **When `ddp_security = "aead"` (controller-mandated):** plain DDP datagrams are **always dropped** (`rejected_auth_packets++`), never passed through.
  - **When `ddp_security = "plain"`:** plain DDP passes straight through to `DdpAssembler` (xLights/WLED/FPP compatible).
- **Pipeline order (authenticate per packet *before* reassembly & FEC):**
  - *TX:* standard DDP packet(s) → (v3) `RS(k, m)` parity generation → AEAD encrypt/tag **each packet independently** with its own `packet_counter` nonce.
  - *RX:* check magic → check replay window (read-only) → **verify AEAD tag + decrypt immediately per packet** (never spend reassembly RAM on unauthenticated bytes) → **only after tag verification passes, update/advance the replay window** → (v3) buffer decrypted shards in a 2-frame slot (`current` + `previous` `frame_seq`, handles out-of-order UDP naturally) and reconstruct missing shards if `>= k` arrive → de-encapsulate → pass standard DDP bytes straight to `DdpAssembler` / `FrameQueue` / renderer.
- **AAD binding:** Pass the entire **16-byte cleartext outer header** (`magic ‖ session_tag ‖ pkt_counter`) as AEAD Associated Data (AAD) so tampering with any outer-header byte invalidates the `Poly1305` tag.
- **12-byte nonce:** `4B nonce_prefix || 8B packet_counter` (unique per packet).
- **Replay protection:** 64-bit sliding window on `packet_counter`. Check (read-only) before decrypting for fast replay rejection, **but never advance/slide the window until *after* `Poly1305` verification succeeds** — otherwise a single forged packet with a huge `pkt_counter` slides the window forward and locks out the legitimate client.
- **MTU safety:** Keep DDP payload `<= 1,400 B` so total packet stays safely under `1,500 B` Ethernet MTU.
- **Revocation:** `DELETE /api/v1/session`, `DELETE /api/v1/admin/session/:id`, lease expiration, or `POST /api/v1/admin/reset` invalidates the key immediately.
- **Operator visibility:** Rejected packets increment `rejected_auth_packets` in server-side logs and `/metrics` / OTEL observability (**not** pushed over client-facing SSE telemetry).

#### Optional Kernel Rate-Limiting on RPi 5 (`nftables`)

AEAD cannot stop a volumetric flood of packets carrying a valid `magic` + `session_tag` from burning CPU on `Poly1305` checks (~`1 µs`/pkt on Cortex-A76). On Raspberry Pi 5, you can restrict and rate-limit UDP `:4048` in kernel space before packets ever reach userspace:

```bash
# Replace 192.168.1.50 with your controller client IP.
# Baseline: 50 Hz × 7 pkts/frame (v3 RS 5+2) = 350 pps → 600 pps leaves headroom.
sudo nft add table inet rustyled
sudo nft 'add chain inet rustyled input { type filter hook input priority 0; policy accept; }'
sudo nft add rule inet rustyled input udp dport 4048 ip saddr 192.168.1.50 limit rate 600/second burst 100 packets accept
sudo nft add rule inet rustyled input udp dport 4048 drop

# Inspect or remove later:
# sudo nft list table inet rustyled
# sudo nft delete table inet rustyled
```

*(For persistent rules across reboots, add the table definition to `/etc/nftables.conf` and enable `nftables.service`. On IPv6 LANs, add a matching `ip6 saddr` rule before the final `drop`.)*

---

## 6. L4 Encapsulation & `RS(k, m)` FEC Analysis (Live Streaming Only)

Applies strictly to **live UDP streaming** (autonomous playlists are uploaded over the reliable REST/HTTPS control channel, not UDP). Target baseline: **Raspberry Pi 5**, `2,000` RGB LEDs (`6,000 B`/frame) @ **`50 Hz`** (`20.0 ms` frame budget, `15.31 ms` SPI wire time).

### Bandwidth Overhead (`5` even `1,200 B` data shards + `2` parity shards, `10 B` DDP + `4 B` FEC + `32 B` AEAD + `28 B` IP/UDP)

| Mode | Pkts / Frame | Per-Pkt Wire Size | Frame Wire Size | Bandwidth @ `50 Hz` | vs. Plain DDP |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **Plain DDP** (`4×1,440 + 240`) | 5 | ≤ `1,478 B` | `6,190 B` | **`2.48 Mbps`** (`302 KiB/s`) | baseline |
| **AEAD only** (`ChaCha20-Poly1305`) | 5 | `1,270 B` | `6,350 B` | **`2.54 Mbps`** (`310 KiB/s`) | `+2.6%` |
| **AEAD + RS(5, 2)** | 7 | **`1,274 B`** | `8,918 B` | **`3.57 Mbps`** (`435 KiB/s`) | **`+44.1%`** |

- **`1,274 B` on the wire** leaves **`226 B` headroom** under `1,500 B` Ethernet MTU (zero IP fragmentation).
- **`3.57 Mbps`** is **`0.36%` of 1 Gbps Ethernet** (and negligible on good Wi-Fi 6).
- Even `1,200 B` shards divide `6,000 B` cleanly (`6,000 / 5 = 1,200 B`, zero padding waste). Survives any **2 lost packets per frame** (up to **40%** loss).

### CPU & Memory Overhead (RPi 5, Cortex-A76 @ 2.4 GHz)

| Resource | Estimate | % of Budget |
| :--- | :--- | :---: |
| **`ChaCha20-Poly1305`** (`8.5 KB`/frame) | ~**`6–17 µs`**/frame | `< 0.1%` of `20 ms` |
| **`RS(5, 2)` decode — no loss** | **`~0 µs`** (skip parity) | `0%` |
| **`RS(5, 2)` decode — 1–2 lost shards** | ~**`10–40 µs`**/frame (est.) | `< 0.2%` of `20 ms` |
| **Worst-case total CPU** | **`< 60 µs`**/frame | **`< 0.3%`** of 1 core |
| **Shard staging RAM (2 in-flight frames)** | **`16.6 KiB`** (`2 × 7 × 1,214 B`) | negligible |
| **`FrameQueue` (`depth = 3`) + keys/tables** | **`~19 KiB`** | negligible |
| **Total extra RAM** | **`< 40 KiB`** | `0.0005%` of 8 GB |

- **Long Wi-Fi burst drops:** Per-frame `RS(k, m)` heals short drops (up to `m` lost shards per frame), not multi-hundred-ms Wi-Fi outages/roams — those rely on `FrameQueue` (`60 ms` cushion at `depth = 3`) and `idle_action = "hold-then-blank"`.

### v2 vs. v3 Scope Recommendation

- **Include in v2:** The L4 AEAD envelope (`0xDF...` magic, `session_tag`, `packet_counter`, Poly1305 tag) **plus** a tiny reserved **`4 B` inner framing header** inside the ciphertext (`1B inner_type`, `1B frame_seq`, `1B shard_idx`, `1B k|m` packed 4-bit nibbles — with `inner_type = 0x01` raw DDP in v2; `0x02`/`0x03` reserved for RS data/parity). Costs 4 bytes now and guarantees **zero wire-format breaking change** later.
- **Defer to v3:** The actual `RS(k, m)` encoder/decoder, configurable `k`/`m` parameters, and multi-frame shard deadline timers — keeps Phase 2 focused and testable while leaving the `FrameSource` trait, envelope, and `/capabilities` schema cleanly ready for v3.

---

## 7. REST/HTTPS Control Surface (`/api/v1`, mTLS)

| Method | Endpoint | Notes |
| :--- | :--- | :--- |
| **Read-only (info)** | | |
| `GET` | `/api/v1/capabilities` | **Read-only invariants:** board model, `controller_name`, `enabled_features` (declarative feature map driving `501` gating below), logical canvas (`width`, `height`, `max_leds`), physical topology (`num_channels`, `strips` summary with generic `output`/`leds`/`direction`, `scan`, `wiring`, `origin`), optional `transport_params` (e.g. `spi_hz`/`bit_0`/`bit_1`/`reset_bytes` on `rpi5-ws28xx`), `color_order`, `max_brightness`, `wire_time_us`, `max_fps`, `has_power_relay`, `maintenance_mode_supported`, `start_in_maintenance`, supported `pixel_formats`, `patterns` *(flat list in v2; extensible in v3 with per-pattern `params` schema)*, `loss_policies`, `max_sse_clients`, `playback_supported`, `playback_kinds` (`["procedural", "raw_clips"]`), `storage_backend`, `max_playlist_bytes`, `security`, `firmware_version`. |
| `GET` | `/api/v1/state` | `mode` (`maintenance \| idle \| streaming \| self-test \| playback`), `output_enabled`, active lease summary, active playlist/clip info, `uptime_secs`, and full telemetry snapshot. |
| `GET` | `/api/v1/config` | Currently active runtime session config. |
| `GET` | `/api/v1/session` | Query whether a writer session is active (`{ active, session_id, client_name, expires_in_secs }` — **never** exposes the UDP AEAD key). |
| `GET` | `/api/v1/playlists` | List built-in and uploaded playlists/clips (`id`, `name`, `kind: "procedural" \| "raw_clip"`, `source: "builtin" \| "uploaded"`, `bytes`, `duration_secs` / `frame_count`), plus `bytes_used` and `max_playlist_bytes`. *(v3 reserves `kind: "dsl"`.)* |
| `GET` | `/api/v1/playlists/:id` | Inspect metadata and step definition (for procedural playlists) or clip summary (for raw clips) of a single playlist (`404` if unknown). |
| `GET` | `/api/v1/telemetry` | **SSE stream** pushing client stream-health & backpressure telemetry every `500 ms` + immediate alert on overrun / loss / underrun (**no auth-failure events**). Capped at `max_sse_clients` (default `2`, returns `503` when full). |
| `GET` | `/api/v1/openapi.json` | Download generated **OpenAPI 3.1 JSON** specification (from `utoipa` types — never drifts; usable for client codegen / Postman / Insomnia). |
| `GET` | `/docs` *(optional feature `swagger-ui`)* | Interactive **Swagger UI** browsing `/api/v1/openapi.json` (opt-in feature to keep offline/minimal builds lean). |
| `GET` | `/metrics` *(internal port, default `127.0.0.1:9108`)* | **Prometheus exposition endpoint** on a **separate internal scrape port** (decoupled from mTLS control API; avoids `node_exporter`'s default `:9100`) for scraping into Prometheus / Grafana / OTEL Collector (includes `rx_bytes`, `rejected_auth_packets`, `rejected_auth_bytes`, and render-time histograms). |
| **Session & streaming** | | |
| `POST` | `/api/v1/session` | Acquire exclusive writer lease (`{ client_name }`). Returns **`409 Conflict`** (with active `session_id` / `client_name`) if a session already exists — no implicit takeover. On success, returns `{ session_id, expires_in_secs, ddp_security, session_key_b64, nonce_prefix_b64 }`. |
| `POST` | `/api/v1/session/renew` | Heartbeat/liveness check (`X-Session-Id` required): extends session lease TTL (`expires_in_secs`, e.g., `30 s` renewed every `10 s`) and returns `{ session_id, expires_in_secs, mode, output_enabled }`. **Does not** reset the UDP stream idle watchdog or stall timer (hung render thread still blanks LEDs and triggers teardown). Returns `404`/`409` if expired, revoked, or replaced. |
| `DELETE` | `/api/v1/session` | Release **your own** active lease and revoke its UDP key (`X-Session-Id` must match active session; `403`/`409` on mismatch, `404` if none). |
| `POST` | `/api/v1/stream/start` | Explicit stream start marker (`X-Session-Id` required): transitions `idle` → `streaming` and arms stall detection (`stream_stall_timeout_secs`). Returns **`423 Locked`** immediately while in `maintenance` mode (fail fast before sending UDP). *(For `ddp_security = "plain"` with no active session, xLights/WLED UDP still enters `streaming` implicitly.)* |
| `POST` | `/api/v1/stream/stop` | Explicit stream end marker (`X-Session-Id` required, optional `{ blank: true }` default): cleanly transitions `streaming` → `idle`, disarms stall detection, and blanks output while keeping the session lease valid. |
| `PUT` | `/api/v1/config` | Negotiate session params only (`X-Session-Id` required): `target_fps`, `brightness`, `buffer_depth` (`>= 1`; low-latency wired sessions may request `1` or `2`), `loss_policy`, `pixel_format` (`rgb24` — HSV converts to RGB on client), `idle_timeout_secs`, `idle_action` (`"blank"` \| `"hold-then-blank"`), `idle_hold_secs` (physical mapping & hardware timing are **read-only controller invariants**). Changing `target_fps`, `buffer_depth`, or `pixel_format` mid-stream atomically clears `FrameQueue` and resets `frame_seq`. Returns `200` with active config or `422` with structured validation errors. |
| `POST` | `/api/v1/playlists` | Upload procedural step playlist (JSON, same schema as `[[sequence.steps]]`) or pre-rendered frame clip (`RGB24`). Returns `201` with ID + remaining budget, or `413` if exceeding `max_playlist_bytes`. |
| `DELETE` | `/api/v1/playlists/:id` | Delete a stored playlist/clip and reclaim memory. |
| `POST` | `/api/v1/playback/start` | Start autonomous playback (`{ playlist_id, order: "sequential" \| "shuffle", loop_mode: "once" \| N \| "inf", brightness }`); client may disconnect after ACK. Returns **`423 Locked`** while in `maintenance` mode. |
| `POST` | `/api/v1/playback/stop` | Stop playback and return to `idle` (optionally blank output). |
| **Admin (device/service mgmt)** | | *(No RBAC in v2 — separated cleanly for future permissions/admin certs)* |
| `DELETE` | `/api/v1/admin/session/:id` | Forcibly terminate the active session by ID and immediately revoke its UDP session key (query ID via `GET /api/v1/session`). |
| `POST` | `/api/v1/admin/reset` | Clear queue, cancel self-test, revoke active session, restore local defaults, and blank output. |
| `POST` | `/api/v1/admin/clear` | Immediately blank all LEDs (`Rgb::BLACK`). |
| `POST` | `/api/v1/admin/self-test` | Run a compiled-in pattern or built-in/stored sequence locally (`{ pattern \| playlist_id, duration_secs, brightness, params? }`, where optional `params` defaults to `{}` in v2 and carries pattern-specific overrides in v3); returns **`423 Locked`** while in `maintenance` mode. |
| `GET` | `/api/v1/admin/maintenance` | Query hardware output interlock state (`{ maintenance, output_enabled, start_in_maintenance }`). |
| `POST` | `/api/v1/admin/maintenance/enable` | Isolate renderer from physical outputs (stops all SPI DMA writes; optional `{ blank_first: true }` when transitioning from active output; trips relay if `has_power_relay`). |
| `POST` | `/api/v1/admin/maintenance/disable` | Explicitly **unblock** physical SPI outputs so frames can reach the LEDs (emits prominent `warn` audit log). |

### Capability-Gated Endpoints (`501 Not Implemented`)

Not every controller supports the full API surface (e.g., an ESP32 node may disable Prometheus `/metrics`, SSE `/api/v1/telemetry`, or raw clip playlists to save heap/sockets). Rather than returning `404` or scattering `if !supported` checks across handlers, routes are **declaratively bound to controller capabilities** via a single route-to-feature map / middleware guard:

| Feature ID | Bound Route(s) | Driven By |
| :--- | :--- | :--- |
| `prometheus_metrics` | `GET /metrics` | `[observability].prometheus_enabled` *(when `false`, internal `:9108` listener may be omitted to save a socket; hitting `/metrics` on the main API returns `501`)* |
| `sse_telemetry` | `GET /api/v1/telemetry` | `max_sse_clients > 0` |
| `swagger_ui` | `GET /docs` | Compile-time `swagger-ui` feature + config |
| `playback` | `/api/v1/playlists*`, `/api/v1/playback/*` | `playback_supported` |
| `raw_clips` | `POST /api/v1/playlists` (`kind = "raw_clip"`) | `"raw_clips"` in `playback_kinds` *(payload check uses same helper)* |
| `maintenance_mode` | `/api/v1/admin/maintenance/*` | `maintenance_mode_supported` *(cannot be disabled if `start_in_maintenance = true`)* |
| `self_test` | `POST /api/v1/admin/self-test` | Optional per-controller override |

When a disabled route is called, the guard short-circuits with HTTP **`501 Not Implemented`** (distinct from `404` unknown route, `423 Locked` maintenance interlock, and `503` transient capacity limit):

```json
{
  "error": "not_implemented",
  "feature": "prometheus_metrics",
  "controller": "esp32-gledopto-4d",
  "message": "Not implemented for esp32-gledopto-4d controller (prometheus_metrics disabled)"
}
```

- **Up-front discovery:** `GET /api/v1/capabilities` exposes the same `enabled_features` map so clients know what is available before calling optional endpoints (and can still handle `501` uniformly).
- **Single declarative config:** Effective feature state derives from hardware capabilities + config (`[server.features]` optional overrides), never weakening mandated security or maintenance interlocks.
- **Same contract on ESP32:** The `esp-idf-svc` adapter reuses the same mapping so unsupported routes emit uniform `501` stubs without compiling heavy handler code.

### Telemetry Snapshot Fields

- **Client SSE (`/api/v1/telemetry` — throttling & stream health):** `status` (`ok | slow_down | underrun | loss_detected | maintenance`), `mode`, `output_enabled`, `rx_packets`, `rx_bytes` (UDP payload bytes; enables bitrate graphs via `rate(rustyled_rx_bytes_total[1m]) * 8`), `rx_frames`, `rendered_frames`, `gated_frames` (dropped while in maintenance), `dropped_overrun`, `dropped_incomplete`, `partial_frames`, `seq_gaps`, `ooo_packets` (out-of-order packets handled), `underruns`, `queue_depth`, `buffer_capacity`, `measured_fps`, `render_time_us`, `max_fps`, `wire_time_us`, `active_brightness`.
- **Observability (`/metrics` + optional OTLP/HTTP):** All of the above as typed counters/gauges (plus `render_time_us` histogram buckets) **and** operator/security counters (`rejected_auth_packets`, `rejected_auth_bytes`, `stream_stall_teardowns`, `active_session_info`).
- **Companion OS metrics on RPi 5 (`node_exporter` on `:9100`):** Recommended alongside `rustyled` (`:9108`). Adds SoC temperature/throttling, per-core CPU/softirq, RAM/disk, and true L2 NIC wire rate/drops (`node_network_receive_bytes_total` / `_drop_total`) at negligible overhead (`~15–25 MiB` RSS, `< 0.2%` of 1 core at `15 s` scrape, fully decoupled from the `50 Hz` render loop). *(Not used on constrained MCUs like ESP32.)*
- **Reserved v3 FEC metrics** *(added when `RS(k, m)` ships)*: `fec_errors_detected`, `fec_corrections_performed`, `fec_unrecoverable_frames`.

---

## 8. Playback Mode & In-Memory Limits (RPi 5 Estimates)

Two playlist kinds share a pluggable `PlaylistStore` trait (initial implementation: **in-memory only**; disk spillover / compression deferred):

1. **Procedural step playlists** (JSON step sequences over compiled-in Phase 1 Rust pattern generators in `src/filler/` + `src/sequencer.rs` — `duration`/`repeat`/`delay`/`fill`): **`< 1 KB`** in RAM regardless of run time, deterministic `50 Hz` cost, zero interpreter overhead — fits even on constrained controllers (ESP32). *(A runtime-interpreted declarative pattern DSL is deferred to v3 as a third additive `kind = "dsl"` behind the same `PlaylistStore`.)*
2. **Pre-rendered raw frame clips** (`RGB24` = `3 bytes/pixel`, uncompressed @ `50 Hz`):

| Matrix Size | Frame Size (`RGB24`) | Per Second (`50 FPS`) | Per Minute (`3,000` frames) | Per 10 Min | Safe In-Memory Capacity (`3 GB` on 4 GB / `7 GB` on 8 GB RPi 5) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **`144` LEDs** (1 strip) | `432 B` | `21.1 KB` | `1.24 MB` | `12.4 MB` | ~40 hrs / ~94 hrs |
| **`500` LEDs** (1 full strip) | `1.5 KB` | `73.2 KB` | `4.29 MB` | `42.9 MB` | ~11.6 hrs / ~27 hrs |
| **`2,000` LEDs** (4×500 full) | `6.0 KB` | `293 KB` | `17.2 MB` | `172 MB` | ~2.9 hrs / ~6.8 hrs |

- **Default cap:** `[server].max_playlist_bytes = 536870912` (**`512 MiB`** ≈ **30 min** of uncompressed `2,000`-LED @ `50 Hz` playback, leaving >90% of an 8 GB RPi 5 free for OS + daemon). Uploads exceeding the cap fail cleanly with `413 Payload Too Large`.
- **Playback ordering:** `sequential` (as-received) or `shuffle` (randomized selection from playlist items, optionally avoiding immediate back-to-back repeats) with `loop_mode` = `once | N | inf`.
- **Disconnect / reconnect behavior:** Once `POST /api/v1/playlists` + `POST /api/v1/playback/start` are ACKed, playback runs on the controller's render loop completely decoupled from any client connection. The client may stay connected to watch SSE telemetry or issue commands (`stop`, `reset`, `clear`, `self-test`, start another playlist), disconnect cleanly, or reconnect later with **zero effect on active playback**. The idle watchdog only applies to live `streaming` mode.
- **Capabilities advertised:** `playback_supported`, `playback_kinds` (`["procedural", "raw_clips"]` on RPi 5; `["procedural"]` on constrained MCUs), `storage_backend: "memory"`, `max_playlist_bytes`, `playlist_bytes_used`.

---

## 9. Future Controllers Support (Constrained MCUs — Example: Gledopto Elite 4D-EXMU)

The Phase 2 protocol and modular split are deliberately parameterized so future non-RPi controllers fit the **exact same wire contract** primarily via configuration and a thin platform adapter (no core protocol redesign):

### Reference Example: Gledopto Elite 4D-EXMU (`GL-C-618WL`)

| Spec | Value (Public Specs) | Design Impact |
| :--- | :--- | :--- |
| **MCU / SRAM** | Classic ESP32 @ 240 MHz, 520 KB SRAM (~250–300 KB usable heap, no PSRAM assumed) | Fits `FrameBuffer` (`6 KB` @ `2,000` LEDs), `FrameQueue` (`depth = 3`, `18 KB`), DDP assembler, and `ChaCha20-Poly1305` (`~100–250 µs`/frame, `< 1.5%` of `20 ms`). |
| **Flash** | 4–8 MB SPI Flash (~1.5–1.9 MB OTA app slot on 4 MB) | Do **not** pull `tokio`/`axum`/`rustls`/`tracing-subscriber` into the shared core; ESP32 uses a thin `esp-idf-svc` adapter (`std` works there) speaking the same API contract. |
| **Networking** | RJ45 Ethernet + 2.4 GHz Wi-Fi | Hardwired Ethernet gives near-zero UDP loss for DDP `4048`. Use `control_security = "plain"` + `ddp_security = "plain"` on an isolated VLAN / WireGuard (since `plain` + `aead` is illegal — key must never cross plain HTTP). If `mbedtls` fits heap, `mtls` + `aead` works too (`ChaCha20-Poly1305` itself takes only ~`100–250 µs`/frame, `< 1.5%` of `20 ms`). |
| **Outputs & Power** | 4 digital channels (`GPIO 16, 12, 4, 2`), 15 A max / 20 A fuse, onboard power relay | Matches 4-channel `[[hardware.strips]]` using generic `output` names (e.g., `"gpio16"` instead of Linux `"/dev/spidev0.0"`). `max_brightness` protects the 15 A budget; `clear` / `idle_action = "blank"` can optionally trip the relay (`has_power_relay: true`). Note `GPIO 2` and `GPIO 12` are ESP32 strapping pins (buffered on the PCB). |
| **Observability** | Tight heap/sockets | Cap SSE at `max_sse_clients = 1–2` (or `0` to return `501`). Keep `prometheus_enabled` optional (`false` → `501` on `/metrics`) and **OTLP push opt-in** (typically disabled on classic ESP32; let an off-box OTEL Collector scrape/ingest instead). |
| **Playback** | Limited free SRAM | Advertise `playback_kinds = ["procedural"]` (`< 1 KB` playlists) with `max_playlist_bytes = 0` (or `~32–64 KiB` for tiny clips). |

> **Stock WLED Bonus:** Out of the box, the `GL-C-618WL` ships with **WLED**, which already speaks plain **DDP (`UDP 4048`)** — so our Phase 2 client (`ddp_security = "plain"`) can drive a stock Elite 4D-EXMU immediately before writing any custom Rust ESP32 firmware.

*(Exact Flash size `4 MB` vs `8 MB` and Ethernet PHY chip can vary by hardware batch; re-verify against the unit's physical datasheet before writing a custom ESP32 board target.)*

---

## 10. Planned File Layout & Config Additions

### New Files
- `src/protocol.rs` — format-agnostic `PixelFormat`, `LossPolicy`, `IdleAction`, `DdpHeader`, `Capabilities`, `wire_time_us`/`max_fps` math, `SessionConfig` validation, `TelemetrySnapshot`.
- `src/frame_queue.rs` — bounded `FrameQueue` (`drop-oldest`) + telemetry counters.
- `src/remote/mod.rs` — `FrameSource` trait + module exports (`#[cfg(feature = "remote")]`).
- `src/remote/ddp.rs` — `DdpAssembler` (byte-coverage + seq gap tracking) + AEAD unwrap + async UDP `DdpReceiver`.
- `src/remote/telemetry.rs` — unified `TelemetryHub` (counters/gauges/render-time histogram) + `tracing` subscriber setup (stdout/journald JSON or text) fanning out to SSE (no auth-failure events), `GET /api/v1/state`, Prometheus `/metrics`, and optional OTLP/HTTP push exporter for **metrics + logs**.
- `src/remote/api.rs` — `axum` + `rustls` mTLS REST/SSE/metrics router (`serde_json` + `utoipa` `ApiDoc` isolated here; declarative route-to-feature `501 Not Implemented` middleware guard; optional `utoipa-swagger-ui` mount at `/docs` under `swagger-ui` feature).
- `src/remote/playlist.rs` — `PlaylistStore` trait + initial `InMemoryPlaylistStore` (procedural playlists + raw `RGB24` frame clips, `max_playlist_bytes` accounting, `sequential` / `shuffle` playback selector).
- `src/remote/server.rs` — `RemoteServer` orchestrating DDP receiver, HTTPS/mTLS task, render loop, watchdog, self-test, autonomous `playback`, and graceful `Ctrl+C` blanking.
- `src/remote/client.rs` — `RemoteClientRenderer` implementing existing `FrameRenderer` trait (mTLS negotiation, flat 2D-agnostic `N`-pixel DDP/AEAD TX decoupled from `PatternKind`, background SSE telemetry listener).
- `scripts/gen-certs.sh` — one-command helper (via `openssl`) creating CA + server cert (SANs for `127.0.0.1`, `localhost`, `rpi5-1`) + client cert under git-ignored `secrets/` (`chmod 700 secrets`, `600` on private keys).

### Modified Files
- [`Cargo.toml`](../Cargo.toml) — add optional `remote` feature (`tokio`, `axum`, `serde_json`, `utoipa`, `rustls`, `tokio-rustls`, `rustls-pemfile`, `hyper`, `hyper-util`, `chacha20poly1305`, `getrandom`, `tracing`, `tracing-subscriber` — all pure Rust, zero OpenSSL); optional `swagger-ui` feature (`utoipa-swagger-ui`) for interactive `/docs` (check vendored vs build-time download for offline/musl builds); optional `otel` feature for direct OTLP/HTTP metrics + logs export.
- [`src/config.rs`](../src/config.rs) & [`rustyled.example.toml`](../rustyled.example.toml) — add optional `[[hardware.strips]]` (`output` — e.g. `"/dev/spidev0.0"` on RPi 5 or `"gpio16"` on ESP32, `leds`, `direction = "direct" | "reverse"`, falling back to uniform `spi_devices` + `leds_per_channel` + `wiring`), `[server]` (`controller_name`, `http_bind`, `control_security = "mtls" | "plain"`, `api_token` optional, `ddp_bind`, `ddp_security = "aead" | "plain"`, `tls_cert`, `tls_key`, `client_ca`, `start_in_maintenance = true` on `rpi5-ws28xx` / `false` on `sim`, `max_brightness`, `buffer_depth`, `loss_policy`, `max_sse_clients = 2`, `max_playlist_bytes = 536870912`, `idle_timeout_secs`, `idle_action = "blank" | "hold-then-blank"`, `idle_hold_secs = 10.0`, `lease_ttl_secs = 30.0`, `stream_stall_timeout_secs = 30.0` (`0` disables teardown), optional `[server.features]` capability-gate overrides), `[observability]` (`prometheus_enabled = true`, `metrics_bind = "127.0.0.1:9108"`, `log_level`, `log_format` = `"text" | "json"`, `otlp_enabled = false`, `otlp_endpoint`, `otlp_interval_secs`, `service_name`), and `[client]` (`control_security`, `ddp_security`, `tls_cert`, `tls_key`, `server_ca`, `allow_insecure`).
- [`src/main.rs`](../src/main.rs) & [`src/lib.rs`](../src/lib.rs) — add `--serve`, `--remote <HOST[:PORT]>`, `--ddp-port`, `--http-bind`, `--loss-policy`, `--pixel-format`, `--max-brightness`.
- [`.gitignore`](../.gitignore) — ignore `secrets/`, `*.key`, `*.pem`.
- [`Makefile`](../Makefile) & [`.zed/tasks.json`](../.zed/tasks.json) — add `rpi5-server`, `sim-server`, extend `check`.
- [`README.md`](../README.md) & [`AGENTS.md`](../AGENTS.md) — document Phase 2 API, mTLS cert setup, and read-only hardware invariants.

---

## 11. Open Items to Confirm Before Implementation

1. **`rustls` crypto provider on `aarch64-unknown-linux-musl`:** *Deferred to implementation build spike* (check pure-Rust `rustls-rustcrypto` first, then `ring` / `aws-lc-rs`, keeping bundled `rust-lld` with no external C cross-compiler; UDP `chacha20poly1305` is pure Rust either way).
2. ~~**Client `HSV24` wire encoding:**~~ **Settled:** Always send standard **`RGB24`** on the wire (convert HSV→RGB on the client before sending) for zero private DDP type bytes and full xLights/WLED interoperability.
3. ~~**Session lease expiration & renewal:**~~ **Settled:** Explicit heartbeat via **`POST /api/v1/session/renew`** (default `lease_ttl_secs = 30`, client renews every `~10 s`), returning `{ session_id, expires_in_secs, mode, output_enabled }`, paired with explicit **`POST /api/v1/stream/start`** / **`POST /api/v1/stream/stop`** markers. Kept **decoupled** from `idle_timeout_secs` (fast visual blanking) and `stream_stall_timeout_secs` (default `30 s`, `0` disables — tears down the session, revokes the UDP key, blanks LEDs, and increments `stream_stall_teardowns` if `rx_packets` stalls after `stream/start`).
4. ~~**Cert rotation / self-signed workflow:**~~ **Settled:** `scripts/gen-certs.sh` creates a single private CA + per-device leaf certs/keys inside a git-ignored **`secrets/`** directory (`chmod 700` on dir, `600` on keys; `.gitignore` blocks `secrets/`, `*.key`, `*.pem`).
5. ~~**Re-entrant `PUT /api/v1/config`:**~~ **Settled:** Changing `target_fps`, `buffer_depth`, or `pixel_format` mid-stream atomically clears `FrameQueue` and resets `frame_seq` (prevents stale/mismatched frames).
6. ~~**Observability backend scope for Phase 2:**~~ **Settled:** Ship **Prometheus `/metrics`** (`127.0.0.1:9108`, leaving `:9100` free for `node_exporter`) **+ structured `tracing` JSON logs** day one (scraped/shipped via Prometheus, Grafana Alloy, or OTEL Collector). Direct **OTLP/HTTP push (metrics + logs)** remains an optional future `otel` Cargo feature to revisit later.
7. **Future roadmap (post-Phase 2 / v3):**
   - `DDP+FEC` (`RS(k, m)` / XOR) extension behind `FrameSource`.
   - **Declarative pattern DSL** (`playback_kinds` additive `"dsl"`): safe, non-Turing-complete timeline/keyframe schema (or compact bytecode compiled on `POST`) with bounded per-frame ops and zero heap alloc in the render loop — lets clients upload custom procedural animations (`< 10 KB`) without recompiling firmware or spending raw-clip RAM (design TBD later).
   - **Parameterized self-test & pattern discovery:** advertise per-pattern parameter schemas in `GET /api/v1/capabilities` so clients can discover and pass validated `params` to `POST /api/v1/admin/self-test` (and procedural playlists) without hard-coding options.
   - Pixel interpolation for missed sequences.
   - Optional gRPC (`tonic`) facade or binary WebSocket `/stream` over mTLS TCP.
   - **External client integration guardrails:** keep the public REST/DDP contract and `RemoteClientRenderer` / `FrameFiller` / `FrameRenderer` traits 2D-agnostic (flat contiguous `0..N` pixel buffer, single mapping owner on controller unless 1:1 passthrough is configured, negotiable `buffer_depth >= 1`) so out-of-tree clients can layer custom synthesis on top of open-source `rustyled` without forking core.
   - Promote [`docs/TODO-simulator.md`](TODO-simulator.md) into permanent `docs/` architecture documentation.

---

## 12. Verification Plan (Once Implemented)

- **Unit tests (no sockets/hardware):** `protocol.rs` (DDP header round-trip, `RGB24`, `wire_time_us`/`max_fps`, `SessionConfig` rejection cases), `frame_queue.rs` (`drop-oldest`, FIFO, underruns), `remote/ddp.rs` (5-packet reassembly, `apply-partial` vs `drop-incomplete`, 4-bit `seq` wraparound, AEAD encrypt/decrypt + tamper/replay rejection).
- **Build matrix:** `make test`, `make check` (`sim`, `rpi5-ws28xx`, `sim,remote`, `rpi5-ws28xx,remote`, `--all-features`, `aarch64-unknown-linux-musl`), `make rpi5`, `make rpi5-server` — zero warnings, zero `#[allow(dead_code)]`.
- **Desktop loopback e2e:** Generate local certs with `scripts/gen-certs.sh`, run `--serve` on `sim` (`:8443` mTLS + UDP `:4048`), stream from `--remote 127.0.0.1:8443`, verify SSE telemetry, `422` rejection on invalid FPS/brightness, mTLS rejection of uncertified client, `POST /self-test`, and idle watchdog blanking.
- **Hardware e2e (`rpi5-1`):** Deploy `rpi5-server`, stream from workstation, verify telemetry and safe `max_brightness` enforcement.
