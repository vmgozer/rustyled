# TODO v2: Phase 2 — Remote-Controlled LED Controller (Checkpoint)

> **Status:** Design checkpoint — awaiting review, further discussion, and approval before implementation.  
> **Baseline:** Phase 1 committed at `98f7374` (`framebuffer`, `filler`, `sequencer`, `config`, `renderer/sim`, `renderer/rpi5_ws28xx`, `rustyled.example.toml`).

---

## 1. Goal

Turn `rustyled` into a **network-controlled LED controller** so the Raspberry Pi 5 (or a local `sim` instance for desktop testing) runs as a daemon accepting:

- **Control plane:** Device setup/negotiation, lease management, reset/init, clear, self-test, capabilities, and state reporting.
- **Telemetry plane:** Real-time feedback pushed to the client (FPS, queue depth, overruns, underruns, packet loss, auth rejects, backpressure status).
- **Data plane:** High-rate pixel frame streaming from a remote client, buffered and rendered at the negotiated frame rate.

### Key Phase 1 Readiness Check

`FrameBuffer` ([`src/framebuffer.rs`](../src/framebuffer.rs)) is **already** hardware-agnostic (row-major `Vec<Rgb>`). The SPI pulse-encoding buffer (`tx_buf`, 24 B/LED + reset bytes) is strictly isolated inside `SpiChannel` in [`src/renderer/rpi5_ws28xx.rs`](../src/renderer/rpi5_ws28xx.rs). No rewrite of Phase 1 core modules is needed — only a wire-format codec, bounded queue, server daemon, and client `FrameRenderer` adapter.

---

## 2. Settled Design Decisions

| Topic | Decision | Rationale / Notes |
| :--- | :--- | :--- |
| **Control protocol** | **REST/HTTP (JSON)** under `/api/v1/...` | Standard, debuggable with `curl`, clean Rust story, zero `.proto` codegen overhead for Phase 2. |
| **Telemetry feedback** | **SSE (`GET /api/v1/telemetry`)** + snapshot on `GET /api/v1/state` | Pushes periodic stats (~2 Hz) + immediate alerts on overrun, packet loss, underrun, or auth failure. |
| **Data protocol** | **DDP (UDP `4048`)** behind a `FrameSource` trait | Only `5` packets/frame for `2,000` RGB LEDs (`6,000 B`) vs `12` universes for sACN; explicit `PUSH` flag; native support in xLights / WLED / FPP. |
| **UDP loss policy** | Configurable: **`apply-partial`** (default) \| **`drop-incomplete`** | DDP has no retransmission/replay (replay stalls real-time `20 ms` frames). `apply-partial` avoids stalls; `drop-incomplete` prevents tearing for diagnostics. |
| **Buffering & overrun** | Bounded ring buffer, **`depth = 3`**, **`drop-oldest`** | ~60 ms jitter cushion @ 50 Hz; always displays freshest frame for low latency. |
| **Hardware invariants vs. negotiation** | **Read-only invariants** vs. **negotiated session config** | Controller knows its attached strips (`color_order`, `bit_0`, `bit_1`, `reset_bytes`, `spi_hz`, `num_channels`, `leds_per_channel`, `max_brightness`, `wire_time_us`, `max_fps`) — **not negotiable** by remote clients. Clients read them from `/capabilities` and negotiate logical layout/FPS/buffering; controller rejects invalid requests with `422`. |
| **Hardware safety cap** | Local controller `max_brightness` (default `48` on `rpi5-ws28xx`, `255` on `sim`) | Remote clients cannot exceed local `rustyled.toml` safety cap. |
| **Idle watchdog** | `idle_timeout_secs = 5.0`, `idle_action = "blank"` (or `"hold"`) | Crashed/disconnected clients never leave strips stuck at high power. |
| **Control/SSE security** | **mTLS (`rustls`, TLS 1.3)** | Pure Rust (zero OpenSSL C dependency, static `aarch64-unknown-linux-musl` safe). Private CA verifies both server and client certs. |
| **DDP UDP security** | **`ddp_security = "aead"`** (default) via mTLS-bootstrapped **ChaCha20-Poly1305** | `POST /api/v1/session` (over mTLS) mints a fresh 256-bit key + 4-byte nonce prefix. Every UDP packet carries nonce + 16-byte tag + sliding replay window (`+32 B`/pkt, `< 10 µs`/frame on Cortex-A76). Explicit opt-in `"plain"` for xLights/WLED/FPP on an isolated LAN or WireGuard tunnel. |
| **Cargo feature isolation** | Optional feature **`remote`** | Standalone `sim` and `rpi5-ws28xx` builds stay minimal; `make rpi5-server` builds `rpi5-ws28xx,remote` (~3–5 MB static ARM64 binary). |
| **Phase 1 invariants** | All preserved | `default = ["sim"]`, `serde`/`toml` confined to [`src/config.rs`](../src/config.rs) (`serde_json` confined to `src/remote/`), zero `#[allow(dead_code)]`, `48/255` safe bench brightness. |

---

## 3. Architecture Overview

```mermaid
flowchart LR
    subgraph CLIENT["Remote Client (Workstation / xLights / FPP)"]
        CF["FrameFiller / Sequencer"]
        CR["RemoteClientRenderer (FrameRenderer)"]
        CF --> CR
    end

    subgraph CTRL["LED Controller Daemon (--serve on RPi 5 or Sim)"]
        API["HTTPS mTLS :8443 (/api/v1/*)"]
        TEL["mTLS SSE /api/v1/telemetry"]
        DDP["DdpReceiver UDP :4048 (FrameSource)"]
        BUF["Bounded FrameQueue (depth=3, drop-oldest)"]
        LOOP["Paced Render Loop (target_fps, watchdog, self-test)"]
        HW["Rpi5Ws28xxRenderer or DisplaySimRenderer"]

        DDP --> BUF --> LOOP --> HW
        API --> LOOP
        LOOP --> TEL
    end

    CR -->|"HTTPS mTLS JSON (control + key)"| API
    TEL -->|"mTLS SSE (backpressure / loss)"| CR
    CR -->|"DDP UDP :4048 (ChaCha20-Poly1305 AEAD)"| DDP
```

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

## 5. AEAD UDP Packet Envelope (`ddp_security = "aead"`)

1. Client acquires session via `POST /api/v1/session` over **mTLS**.
2. Controller generates a random 256-bit key + 4-byte nonce prefix (via `getrandom`), stores it on the active lease, and returns it inside the mTLS-encrypted JSON response.
3. Each UDP datagram carries:

```text
[4B magic "RDPA"][4B session_tag][8B packet_counter][ChaCha20-Poly1305 ciphertext(DDP header + payload) + 16B tag]
```

- **12-byte nonce:** `4B nonce_prefix || 8B packet_counter` (unique per packet).
- **Replay protection:** 64-bit sliding window on `packet_counter`.
- **MTU safety:** Keep DDP payload `<= 1,400 B` so total packet stays safely under `1,500 B` Ethernet MTU.
- **Revocation:** `DELETE /api/v1/session`, lease expiration, or `POST /api/v1/reset` invalidates the key immediately.
- **Telemetry:** Rejected packets increment `rejected_auth_packets` (never silently ignored).

---

## 6. REST/HTTPS Control Surface (`/api/v1`, mTLS)

| Method | Endpoint | Notes |
| :--- | :--- | :--- |
| `GET` | `/api/v1/capabilities` | **Read-only invariants:** board model, `num_channels`, `leds_per_channel`, `max_leds`, `spi_devices`, `spi_hz`, `bit_0`, `bit_1`, `reset_bytes`, `color_order`, `max_brightness`, `wire_time_us`, `max_fps`, supported `pixel_formats`, `patterns`, `loss_policies`, `ddp_security`, `firmware_version`. |
| `GET` | `/api/v1/state` | `mode` (`idle \| streaming \| self-test`), active lease info, `uptime_secs`, and full telemetry snapshot. |
| `GET` | `/api/v1/config` | Currently active runtime session config. |
| `PUT` | `/api/v1/config` | Negotiate logical `width`, `height`, `scan`, `wiring`, `origin`, `target_fps`, `brightness`, `buffer_depth`, `loss_policy`, `pixel_format` (`rgb24` \| `hsv24`), `idle_timeout_secs`, `idle_action`. Returns `200` with active config or `422` with structured validation errors. |
| `POST` | `/api/v1/session` | Acquire exclusive writer lease (`{ client_name }`, optional `?force=true`). Returns `{ session_id, expires_in_secs, ddp_security, session_key_b64, nonce_prefix_b64 }`. |
| `DELETE` | `/api/v1/session` | Release lease and revoke UDP session key (`X-Session-Id`). |
| `POST` | `/api/v1/reset` | Clear queue, cancel self-test, revoke lease, restore local defaults, blank output. |
| `POST` | `/api/v1/clear` | Immediately blank all LEDs (`Rgb::BLACK`). |
| `POST` | `/api/v1/self-test` | Run built-in pattern locally (`{ pattern, duration_secs, brightness }`). |
| `GET` | `/api/v1/telemetry` | **SSE stream** pushing telemetry every `500 ms` + immediate alert on overrun / loss / underrun / auth reject. |

### Telemetry Snapshot Fields

`status` (`ok | slow_down | underrun | loss_detected`), `mode`, `rx_packets`, `rx_frames`, `rendered_frames`, `dropped_overrun`, `dropped_incomplete`, `partial_frames`, `seq_gaps`, `rejected_auth_packets`, `underruns`, `queue_depth`, `buffer_capacity`, `measured_fps`, `render_time_us`, `max_fps`, `wire_time_us`, `active_brightness`.

---

## 7. Planned File Layout & Config Additions

### New Files
- `src/protocol.rs` — format-agnostic `PixelFormat`, `LossPolicy`, `IdleAction`, `DdpHeader`, `Capabilities`, `wire_time_us`/`max_fps` math, `SessionConfig` validation, `TelemetrySnapshot`.
- `src/frame_queue.rs` — bounded `FrameQueue` (`drop-oldest`) + telemetry counters.
- `src/remote/mod.rs` — `FrameSource` trait + module exports (`#[cfg(feature = "remote")]`).
- `src/remote/ddp.rs` — `DdpAssembler` (byte-coverage + seq gap tracking) + AEAD unwrap + async UDP `DdpReceiver`.
- `src/remote/api.rs` — `axum` + `rustls` mTLS REST/SSE router (`serde_json` isolated here).
- `src/remote/server.rs` — `RemoteServer` orchestrating DDP receiver, HTTPS/mTLS task, render loop, watchdog, self-test, and graceful `Ctrl+C` blanking.
- `src/remote/client.rs` — `RemoteClientRenderer` implementing existing `FrameRenderer` trait (mTLS negotiation, DDP/AEAD TX, background SSE telemetry listener).
- `scripts/gen-certs.sh` — one-command helper (via `openssl`) creating CA + server cert (SANs for `127.0.0.1`, `localhost`, `rpi5-1`) + client cert under untracked `certs/`.

### Modified Files
- [`Cargo.toml`](../Cargo.toml) — add optional `remote` feature (`tokio`, `axum`, `serde_json`, `rustls`, `tokio-rustls`, `rustls-pemfile`, `hyper`, `hyper-util`, `chacha20poly1305`, `getrandom` — all pure Rust, zero OpenSSL).
- [`src/config.rs`](../src/config.rs) & [`rustyled.example.toml`](../rustyled.example.toml) — add `[server]` (`http_bind`, `ddp_bind`, `ddp_security`, `tls_cert`, `tls_key`, `client_ca`, `max_brightness`, `buffer_depth`, `loss_policy`, `idle_timeout_secs`, `idle_action`) and `[client]` (`tls_cert`, `tls_key`, `server_ca`).
- [`src/main.rs`](../src/main.rs) & [`src/lib.rs`](../src/lib.rs) — add `--serve`, `--remote <HOST[:PORT]>`, `--ddp-port`, `--http-bind`, `--loss-policy`, `--pixel-format`, `--max-brightness`.
- [`.gitignore`](../.gitignore) — ignore `certs/`, `*.key`, `*.pem`.
- [`Makefile`](../Makefile) & [`.zed/tasks.json`](../.zed/tasks.json) — add `rpi5-server`, `sim-server`, extend `check`.
- [`README.md`](../README.md) & [`AGENTS.md`](../AGENTS.md) — document Phase 2 API, mTLS cert setup, and read-only hardware invariants.

---

## 8. Open Items to Confirm Before Implementation

1. **`rustls` crypto provider on `aarch64-unknown-linux-musl`:** Confirm `ring` vs. `aws-lc-rs` cross-compiles cleanly with bundled `rust-lld` (no external C cross-compiler; note `ring` may need a C compiler on `musl` — check pure-Rust `rustls-rustcrypto` or `aws-lc-rs` options before committing!).
2. **Client `HSV24` wire encoding:** Standard DDP has no widely used `HSV24` type byte — pick whether to use a documented private `data_type` byte (e.g., `0x81` when negotiated via `PUT /api/v1/config`) or always encode `RGB24` on the wire for maximum DDP interoperability.
3. **Session lease expiration & renewal:** Should the lease expire purely on `idle_timeout_secs` of UDP/control inactivity, or have an explicit heartbeat (`POST /api/v1/session/renew`)?
4. **Cert rotation / self-signed workflow:** Confirm `scripts/gen-certs.sh` with a single private CA + per-device leaf certs (`server.crt`, `client.crt`) fits your home/bench setup.
5. **Re-entrant `PUT /api/v1/config`:** Decide whether changing `width`/`height`/`wiring` mid-stream clears the queue & resets `frame_seq` atomically (recommended).
6. **Future roadmap (post-Phase 2):**
   - `DDP+FEC` (XOR / Reed-Solomon) extension behind `FrameSource`.
   - Pixel interpolation for missed sequences.
   - Optional gRPC (`tonic`) facade or binary WebSocket `/stream` over mTLS TCP.
   - Promote [`docs/TODO-simulator.md`](TODO-simulator.md) into permanent `docs/` architecture documentation.

---

## 9. Verification Plan (Once Implemented)

- **Unit tests (no sockets/hardware):** `protocol.rs` (DDP header round-trip, `RGB24`/`HSV24`, `wire_time_us`/`max_fps`, `SessionConfig` rejection cases), `frame_queue.rs` (`drop-oldest`, FIFO, underruns), `remote/ddp.rs` (5-packet reassembly, `apply-partial` vs `drop-incomplete`, 4-bit `seq` wraparound, AEAD encrypt/decrypt + tamper/replay rejection).
- **Build matrix:** `make test`, `make check` (`sim`, `rpi5-ws28xx`, `sim,remote`, `rpi5-ws28xx,remote`, `--all-features`, `aarch64-unknown-linux-musl`), `make rpi5`, `make rpi5-server` — zero warnings, zero `#[allow(dead_code)]`.
- **Desktop loopback e2e:** Generate local certs with `scripts/gen-certs.sh`, run `--serve` on `sim` (`:8443` mTLS + UDP `:4048`), stream from `--remote 127.0.0.1:8443`, verify SSE telemetry, `422` rejection on invalid FPS/brightness, mTLS rejection of uncertified client, `POST /self-test`, and idle watchdog blanking.
- **Hardware e2e (`rpi5-1`):** Deploy `rpi5-server`, stream from workstation, verify telemetry and safe `max_brightness` enforcement.
