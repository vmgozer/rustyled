# Glossary

Project-specific acronyms, protocols, hardware concepts, and terminology used across **rustyled** documentation, with links to canonical specifications and datasheets.

## Security & Cryptography

| Term | Expansion | Description & Reference |
| :--- | :--- | :--- |
| **AEAD** | Authenticated Encryption with Associated Data | Encryption scheme that provides confidentiality, integrity, and authenticity in one pass — tampering or forging a packet invalidates its authentication tag. ([RFC 5116](https://datatracker.ietf.org/doc/html/rfc5116)) |
| **ChaCha20-Poly1305** | ChaCha20 stream cipher + Poly1305 MAC | Fast, pure-software AEAD cipher requiring no hardware AES acceleration (ideal for both Cortex-A76 and ESP32). Uses a 256-bit key, 96-bit (12 B) nonce, and 128-bit (16 B) auth tag. ([RFC 8439](https://datatracker.ietf.org/doc/html/rfc8439)) |
| **CSPRNG** | Cryptographically Secure Pseudo-Random Number Generator | Unpredictable random source (e.g., OS `getrandom` syscall) used to mint ephemeral session keys and nonce prefixes. ([RFC 4086](https://datatracker.ietf.org/doc/html/rfc4086)) |
| **mTLS** | Mutual Transport Layer Security | TLS where *both* server and client present certificates signed by a trusted CA and verify each other during the handshake. ([RFC 8446](https://datatracker.ietf.org/doc/html/rfc8446)) |
| **Nonce** | Number Used Once | Unique value combined with a key for each encrypted message; reusing a nonce with the same key breaks ChaCha20-Poly1305 security. Constructed here as `4 B nonce_prefix \|\| 8 B packet_counter`. ([RFC 8439](https://datatracker.ietf.org/doc/html/rfc8439)) |
| **Replay Window** | Anti-Replay Sliding Window | Receiver-side bitmask tracking recently accepted packet counters (64-bit in `rustyled`) to reject duplicate/replayed UDP packets while still permitting small out-of-order arrivals. ([RFC 4303 §3.4.3](https://datatracker.ietf.org/doc/html/rfc4303#section-3.4.3)) |
| **SAN** | Subject Alternative Name | X.509 certificate extension listing valid hostnames and IPs (e.g., `DNS:rpi5-1`, `IP:127.0.0.1`). ([RFC 5280 §4.2.1.6](https://datatracker.ietf.org/doc/html/rfc5280#section-4.2.1.6)) |
| **TLS 1.3** | Transport Layer Security 1.3 | Modern cryptographic transport protocol securing HTTP control traffic (`rustls` in `rustyled`). ([RFC 8446](https://datatracker.ietf.org/doc/html/rfc8446)) |
| **WireGuard** | WireGuard VPN | Lightweight kernel/userspace VPN tunnel useful for securing unmodified plain-DDP senders (xLights/WLED/FPP) across untrusted networks. ([wireguard.com](https://www.wireguard.com/)) |

## Networking, Streaming & APIs

| Term | Expansion | Description & Reference |
| :--- | :--- | :--- |
| **DDP** | Distributed Display Protocol | Lightweight UDP (`4048`) protocol by 3waylabs for streaming large RGB pixel arrays with a 10-byte header, flat 32-bit byte offsets, and a `PUSH` frame-latch flag (no universe slicing). ([3waylabs.com/ddp](http://www.3waylabs.com/ddp/)) |
| **DMX512** | Digital Multiplex (512 channels) | Legacy stage-lighting protocol limiting each "universe" to 512 bytes (170 RGB pixels). ([ANSI E1.11](https://tsp.esta.org/tsp/documents/published_docs.php)) |
| **FEC / EC** | Forward Error Correction / Erasure Coding | Adding redundant parity packets so a receiver can reconstruct lost datagrams without requesting retransmission (deferred to v3 in `rustyled`). ([Wikipedia: Forward error correction](https://en.wikipedia.org/wiki/Forward_error_correction)) |
| **FPP** | Falcon Player | Popular open-source show player for pixel installations with native DDP output. ([github.com/FalconChristmas/fpp](https://github.com/FalconChristmas/fpp)) |
| **L4** | Transport Layer (OSI Layer 4) | UDP/TCP layer where `rustyled`'s AEAD (and future FEC) packet envelope sits, keeping standard DDP unchanged inside. ([ISO/IEC 7498-1](https://en.wikipedia.org/wiki/OSI_model)) |
| **MTU** | Maximum Transmission Unit | Largest frame payload allowed without IP fragmentation (`1,500 B` on standard Ethernet; keep encapsulated UDP packets below this). ([RFC 1191](https://datatracker.ietf.org/doc/html/rfc1191)) |
| **OOO** | Out-of-Order (packet delivery) | UDP datagrams arriving in a different sequence than sent (e.g., packet `3` before packet `2`); handled by the replay window and shard reassembly buffer. |
| **OpenAPI** | OpenAPI Specification (3.1) | Machine-readable JSON/YAML contract describing REST API endpoints and schemas (generated from Rust types via `utoipa` at `GET /api/v1/openapi.json`). ([spec.openapis.org](https://spec.openapis.org/oas/latest.html)) |
| **REST** | Representational State Transfer | Resource-oriented HTTP/JSON API style used for `/api/v1/...` control endpoints. |
| **RS(`k`, `m`)** | Reed-Solomon Erasure Code | FEC code turning `k` data shards into `k + m` total shards so **any** `m` lost packets per frame can be reconstructed (e.g., `RS(5, 2)` heals any 2 lost packets out of 7). ([Wikipedia: Reed–Solomon](https://en.wikipedia.org/wiki/Reed%E2%80%93Solomon_error_correction)) |
| **sACN / E1.31** | Streaming Architecture for Control Networks | Multicast/unicast DMX-over-IP standard (`UDP 5568`) capped at 512 bytes per universe; alternative to DDP. ([ANSI E1.31](https://tsp.esta.org/tsp/documents/published_docs.php)) |
| **SSE** | Server-Sent Events | Unidirectional HTTP streaming mechanism (`text/event-stream`) used by `/api/v1/telemetry` to push live backpressure stats to clients. ([HTML Living Standard](https://html.spec.whatwg.org/multipage/server-sent-events.html)) |
| **Swagger UI** | Swagger UI | Interactive browser UI rendering an OpenAPI specification (opt-in `swagger-ui` feature at `GET /docs`). ([swagger.io/tools/swagger-ui](https://swagger.io/tools/swagger-ui/)) |
| **UDP** | User Datagram Protocol | Connectionless, low-latency datagram transport used by DDP; no built-in ordering, delivery guarantee, or encryption. ([RFC 768](https://datatracker.ietf.org/doc/html/rfc768)) |
| **WLED** | WLED Firmware | Widely used open-source ESP8266/ESP32 LED firmware with native plain DDP input (ships pre-installed on Gledopto Elite 4D-EXMU). ([kno.wled.ge](https://kno.wled.ge/)) |
| **xLights** | xLights Sequencer | Open-source LED show sequencer that can stream live frames over DDP. ([xlights.org](https://xlights.org/)) |

## Observability & Telemetry

| Term | Expansion | Description & Reference |
| :--- | :--- | :--- |
| **Grafana** | Grafana | Open-source dashboarding and alerting UI querying Prometheus/Loki/OTEL backends. ([grafana.com/docs/grafana](https://grafana.com/docs/grafana/latest/)) |
| **Loki** | Grafana Loki | Log aggregation system paired with Grafana for retaining structured JSON daemon logs. ([grafana.com/docs/loki](https://grafana.com/docs/loki/latest/)) |
| **OTEL / OTLP** | OpenTelemetry / OpenTelemetry Protocol | Vendor-neutral standard for exporting metrics, logs, and traces (opt-in OTLP/HTTP export in `rustyled`). ([opentelemetry.io/docs/specs/otlp](https://opentelemetry.io/docs/specs/otlp/)) |
| **Prometheus** | Prometheus | Pull-based time-series metrics system scraping exposition text at `GET /metrics` (`127.0.0.1:9108`, avoiding `node_exporter`'s default `:9100`). ([prometheus.io/docs](https://prometheus.io/docs/introduction/overview/)) |

## Hardware, Signal Integrity & Color

| Term | Expansion | Description & Reference |
| :--- | :--- | :--- |
| **ADuM1201** | Analog Devices Dual-Channel Digital Isolator | Magnetic digital isolator providing 2.5 kVrms galvanic isolation and 3.3 V-to-5 V level shifting; Channel B runs Side 1→2 (`VIB` Pin 3 → `VOB` Pin 6), Channel A runs Side 2→1 (`VIA` Pin 7 → `VOA` Pin 2). ([analog.com/en/products/adum1201.html](https://www.analog.com/en/products/adum1201.html)) |
| **BOM** | Bill of Materials | Complete component list, electrical ratings, and part notes for a hardware build. |
| **Creepage & Clearance** | Creepage / Clearance Distance | Minimum surface path (creepage) and air gap (clearance) across an isolation barrier (`2.5–4 mm` beneath `U1`). |
| **DIN** | Data In | Single-wire addressable LED serial data input pin on WS2811/WS2812B strips. |
| **DMA** | Direct Memory Access | Hardware peripheral transfer (RP1 SPI DMA on RPi 5) streaming bytes from RAM to pins without CPU bit-banging. |
| **Galvanic Isolation** | Galvanic Isolation | Electrical separation of power/ground domains (`GND1` vs. `GND2`) preventing ground loops and protecting the host computer from LED PSU faults. |
| **HSV** | Hue, Saturation, Value | Cylindrical color model (`0..=255` per channel in `rustyled`) separating *color* (`H`), *purity* (`S`), and *brightness* (`V`). ([Wikipedia: HSL and HSV](https://en.wikipedia.org/wiki/HSL_and_HSV)) |
| **LUT** | Lookup Table | Precomputed table (`const fn build_lut`) mapping each color byte (`0..=255`) directly to its 8-byte SPI pulse expansion. |
| **MCU** | Microcontroller Unit | Resource-constrained single-chip controller (e.g., ESP32 in the Gledopto Elite 4D-EXMU). |
| **MOSI** | Master Out, Slave In | Primary unidirectional serial data output pin from an SPI controller. |
| **musl** | musl libc | Lightweight Linux C standard library enabling tiny, fully static ARM64 cross-compiled binaries (`aarch64-unknown-linux-musl`). ([musl.libc.org](https://musl.libc.org/)) |
| **NZR** | Non-Return-to-Zero (pulse-width encoded) | Self-clocking single-wire timing format used by WS2811/WS2812B LEDs (`800 kHz`, `1.25 µs`/bit). |
| **OTA** | Over-the-Air Update | Flashing firmware remotely over network, dividing flash into dual app partitions. |
| **PWM** | Pulse-Width Modulation | Rapidly switching LED drive current to control perceived brightness. |
| **RGB** | Red, Green, Blue | Additive color model matching the 3 physical LED dies inside each addressable pixel. |
| **RMT** | Remote Control Transceiver (ESP32) | Hardware pulse-timing peripheral used on ESP32 to drive WS28xx strips cleanly without bit-banging. ([Espressif RMT Docs](https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/peripherals/rmt.html)) |
| **SPI** | Serial Peripheral Interface | Synchronous serial bus repurposed (`6.4 MHz`, `SPI_MODE_0`: `CPOL=0, CPHA=0`) to generate exact WS28xx waveforms via DMA. |
| **SRAM / PSRAM** | Static RAM / Pseudo-Static RAM | On-chip MCU memory (`SRAM`, e.g., 520 KB on classic ESP32) vs. optional external SPI RAM (`PSRAM`). |
| **WS2811 / WS2812B** | WorldSemi Addressable LED ICs | `800 kHz` single-wire RGB LED driver ICs (`24` bits/pixel, `> 280 µs` LOW reset latch on WS2812B-V5 / modern WS2811). ([WS2811 PDF](http://www.adafruit.com/datasheets/WS2811.pdf), [WS2812B PDF](https://cdn-shop.adafruit.com/datasheets/WS2812B.pdf)) |

---

*For controller, LED IC, and isolator datasheets & SDK guides, see [Hardware & Platform References](references.md).*
