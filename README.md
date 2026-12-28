# rustyled

A 4-channel hardware SPI LED driver in Rust for **Raspberry Pi 5**, built to drive up to **2,000 addressable LEDs** (WS2811 / WS2812B, 500 per channel) at a locked **50 Hz** refresh frame rate across galvanically isolated **ADuM1201** links.

## Features

- **Modular architecture:** Decoupled `FrameBuffer` + `MatrixMapper` (supports fractional strip folding, serpentine/progressive, horizontal/vertical, all 4 origins), `FrameFiller` patterns, `PatternSequencer` (repeat, fractional-second delay, transition fill, list loops), and pluggable `FrameRenderer` backends (`sim` default, `rpi5-ws28xx` for hardware).
- **External runtime config:** TOML config file (`rustyled.toml`, auto-loaded if present or via `--config <PATH>`) with **defaults → config file → CLI flags** precedence — tweak matrix layout, wiring, dot appearance, `ADuM1201` waveform bytes, RGB/GRB order, and multi-step sequences with zero recompilation. See [`rustyled.example.toml`](rustyled.example.toml).
- **Desktop LED matrix simulator:** Pure-Rust `winit` + `softbuffer` window (runtime `dlopen`, no `-dev` packages needed) with configurable dot shape (`square` / `rounded`), independent H/V gaps, live brightness (`+/-`), pattern cycling (`N`/`P`), and interactive pixel diagnostics (`interactive` pattern).
- **4× parallel hardware SPI DMA:** Uses `SPI0`, `SPI1`, `SPI3`, and `SPI5` concurrently via `std::thread::scope` (~15.3 ms wire time per frame, ~4.7 ms headroom at 50 Hz).
- **Compile-time waveform LUT:** `const fn` 256×8 expansion table at `6.4 MHz` (`1.25 µs`/byte = `800 kHz` LED timing), tuned for `ADuM1201ARZ` pulse-width distortion.
- **Zero C cross-compile toolchain:** Cross-compiles to a **~560 KB statically linked ARM64 binary** (`aarch64-unknown-linux-musl`, `cortex-a76`) using Rust's bundled `rust-lld` with zero GUI dependencies.
- **Hardware & isolation reference docs:** Full schematics, RPi 5 header mapping, BOM, power budget, cable termination, and OS setup included in [`docs/`](docs/README.md).

## Documentation

| Guide | Summary |
| --- | --- |
| [Docs Index](docs/README.md) | Overview of all documentation |
| [System Architecture & Timing](docs/architecture.md) | Block diagram, RP1 DMA frame budget, and 8-bit SPI waveform tuning |
| [Hardware Reference & Schematics](docs/hardware-reference.md) | Schematic, RPi 5 pinout map, ADuM1201 checklist, BOM, and 12 V WS2811 power budget |
| [Physical Design & Cabling](docs/physical-design.md) | Isolation creepage/clearance, grounding, Belden 9770/9939 cable termination, strain relief, and power injection |
| [Raspberry Pi 5 Setup](docs/raspberry-pi-setup.md) | Enabling 4× SPI overlays and setting `spidev.bufsiz=65536` |
| [Single-Channel Reference (Rev 4)](docs/rpi-led-schematics-latex.md) | Canonical Rev 4 hardware reference with embedded `schematics.jpg`, LaTeX math, and Python test code |
| [Glossary](docs/glossary.md) | Acronyms, protocols, crypto, observability, and hardware terminology with external spec links |
| [Hardware & Platform References](docs/references.md) | RPi 5 / RP1, WS2811/WS2812B, ADuM1201, and Gledopto Elite 4D-EXMU (ESP32) datasheets & SDK guides |

## Quick Start

### 1. Prepare the Raspberry Pi 5

Enable `SPI0`, `SPI1`, `SPI3`, and `SPI5` and raise `spidev.bufsiz=65536` — see [docs/raspberry-pi-setup.md](docs/raspberry-pi-setup.md).

### 2. Run the Desktop Simulator (Default Feature)

```bash
cargo run            # or: make sim
# Example: fractional folding of a 144-LED strip into 48x3 serpentine
cargo run -- --width 48 --height 3 --channels 1 --leds-per-channel 144 --wiring serpentine --pattern chaser
# Example: square LED dots with custom gaps
cargo run -- --dot-shape square --gap-h 1 --gap-v 4
```

Simulator keyboard controls: `Up`/`Down` or `+`/`-` adjust brightness, `N`/`P` (or `Left`/`Right` in non-interactive patterns) cycle patterns, `Esc` quits. In `--pattern interactive`, arrow keys move the `(x, y)` cursor, `m` toggles **RGB / HSV** mode, `r`/`g`/`b` adjust channels (`+16`, `Shift`=`-16`) in RGB mode or cycle Hue families (R/O/Y, G/C, B/M) in HSV mode, `Shift+Left`/`Right` adjust `V` (Value), `Shift+Up`/`Down` adjust `S` (Saturation), and the terminal accepts `x 0..47`, `y 0..2`, `rgb 255 0 0`, `hsv 85 255 48`, `all`, `clear`, `status`, and `quit`.

### 3. Cross-Compile (from Linux x86_64)

```bash
make setup    # one-time: adds aarch64-unknown-linux-musl target
make rpi5     # builds static ARM64 release binary (rpi5-ws28xx, cortex-a76)
```

Output binary: `target/aarch64-unknown-linux-musl/release/rpi5-quad-spi-leds`

> **Note:** Development hosts do not have `/dev/spidev*`, so run `make test` / `make check` / `make rpi5` locally and execute the `rpi5-ws28xx` binary on the RPi 5. Default brightness is `48/255` (~19%) on `rpi5-ws28xx` and `220/255` (~86%) on `sim`.

For a native build directly on the Raspberry Pi 5 (`make` auto-detects `/proc/device-tree/model`):

```bash
make build    # or: cargo build --release --no-default-features --features rpi5-ws28xx
./target/release/rpi5-quad-spi-leds
```

### 4. Deploy & Run

Override defaults via CLI arguments or an untracked `Makefile.local`:

```make
# Makefile.local
RPI_HOST = pi@raspberrypi.local
RPI_DIR  = ~/rustyled
```

```bash
make deploy   # builds rpi5 and rsyncs to $(RPI_HOST):$(RPI_DIR)/
make run      # deploys and runs interactively over ssh -t
```

### 5. Remote Controller Mode & Structured Logging (Phase 2, feature: `remote`)

Generate local mutual-TLS (mTLS 1.3) certificates once into git-ignored `secrets/`:

```bash
./scripts/gen-certs.sh
```

Run the desktop simulator as a remote controller daemon and stream from a second terminal (with timestamped structured logs teed to `logs/`):

```bash
# Terminal 1 (server):
make sim-server ARGS="--log-file logs/server.log --log-format json"

# Terminal 2 (client):
cargo run --features remote -- \
  --remote 127.0.0.1:8443 \
  --pattern rainbow \
  --brightness 220 \
  --log-file logs/client.log \
  --log-format json
```

Cross-compile the static ARM64 remote daemon for Raspberry Pi 5 with `make rpi5-server` (starts in fail-safe `maintenance` mode with `max_brightness = 48`).

| Flag (`--features remote`) | Default | Description |
| --- | --- | --- |
| `--serve` | off | Run as remote controller daemon (REST/mTLS + DDP UDP + `:9108/metrics`) |
| `--remote <HOST[:PORT]>` | — | Stream rendered frames to a remote controller (default port `8443`) |
| `--http-bind <ADDR:PORT>` | `0.0.0.0:8443` | Control plane bind address |
| `--ddp-port <PORT>` | `4048` | DDP UDP port |
| `--loss-policy <POLICY>` | `apply-partial` | `apply-partial` \| `drop-incomplete` |
| `--pixel-format <FMT>` | `rgb24` | Wire pixel format (`rgb24`) |
| `--max-brightness <0..=255>` | `48` hw / `255` sim | Controller safety cap |
| `--control-security <MODE>` | `mtls` | `mtls` \| `plain` |
| `--ddp-security <MODE>` | `aead` | `aead` \| `plain` |
| `--allow-insecure` | off | Explicitly opt in to `plain` HTTP / DDP on the client |
| `--log-file <PATH>` | *(stderr only)* | Tee timestamped logs to `PATH` (append mode; also `[observability].log_file` in `rustyled.toml`; ANSI disabled when writing to file) |
| `--log-level <LEVEL>` | `info` | `error` \| `warn` \| `info` \| `debug` \| `trace` (overridden by `RUST_LOG` if set) |
| `--log-format <FMT>` | `text` | `text` \| `json` |

> **Note:** `logs/` and `secrets/` are git-ignored. See [`rustyled.example.toml`](rustyled.example.toml) for matching `[server]`, `[observability]`, and `[client]` TOML keys.

### Zed Editor Tasks

[`.zed/tasks.json`](.zed/tasks.json) includes preconfigured tasks for checking, building (`musl` release/debug, `glibc`), deploying, and running on the Pi. Launch them in Zed with `Alt+Shift+T` (`task: spawn`).

## Repository Layout

```text
.
├── AGENTS.md                   # Conventions & hardware invariants for AI agents
├── Cargo.toml                  # Package manifest (rpi5-quad-spi-leds)
├── Makefile                    # Cross-compile, deploy, and run targets
├── .cargo/config.toml          # Linker & cortex-a76 flags for ARM64 targets
├── .zed/tasks.json             # Zed task runner shortcuts (incl. gh markdown-preview)
├── rustyled.example.toml       # Commented external TOML config template (copy to rustyled.toml)
├── src/
│   ├── lib.rs                  # Library crate root exposing public core modules
│   ├── main.rs                 # CLI parser, config merge, backend selection & 50 Hz loop
│   ├── config.rs               # Isolated TOML config loader & ColorOrder
│   ├── framebuffer.rs          # Rgb, MatrixConfig, FrameBuffer & MatrixMapper
│   ├── sequencer.rs            # Repeat, fractional-second delay, transition fill & loops
│   ├── filler/                 # Pattern generators (rainbow, matrix-test, chaser, gradient, solid, interactive)
│   └── renderer/
│       ├── mod.rs              # FrameRenderer trait & RenderEvent
│       ├── rpi5_ws28xx.rs      # Hardware backend (spidev DMA, feature: rpi5-ws28xx)
│       └── sim.rs              # Desktop simulator (winit + softbuffer, feature: sim)
└── docs/
    ├── README.md               # Documentation index
    ├── architecture.md         # System architecture, timing & SPI waveform encoding
    ├── hardware-reference.md   # Schematics, pinout map, BOM & power budget
    ├── physical-design.md      # Isolation, cabling, strain relief & signal integrity
    ├── raspberry-pi-setup.md   # RPi 5 boot overlays & spidev buffer config
    ├── rpi-led-schematics-latex.md # Canonical Rev 4 single-channel reference (LaTeX)
    ├── rpi-led-schematics.md   # Non-LaTeX Rev 4 copy (kept for alt renderers)
    ├── schematics.jpg          # Rev 4 wiring schematic (incl. R0 33 Ω)
    └── images/                 # Hand-crafted standalone SVGs (architecture, schematic, waveform)
```

## Makefile Targets

| Target | Description |
| --- | --- |
| `make help` | List available targets |
| `make setup` | Install `aarch64-unknown-linux-musl` Rust target |
| `make setup-gnu` | Install `aarch64-unknown-linux-gnu` target (optional) |
| `make info` | Show detected `HOST_ARCH`, `RPI_MODEL`, and active `MODE` |
| `make test` | Run unit tests (no hardware or display needed) |
| `make check` | Run `cargo check` for `sim`, `rpi5-ws28xx`, `--all-features`, and RPi 5 (`musl`) |
| `make build` | Build for detected `MODE` (`sim` on workstation, native `rpi5-ws28xx` on Pi 5) |
| `make sim` / `make sim-release` | Run desktop LED matrix simulator (`ARGS="..."` passes CLI flags) |
| `make sim-server` | Run desktop simulator as Phase 2 remote controller (`--features remote -- --serve`) |
| `make rpi5` | Cross-compile static release binary for RPi 5 (`rpi5-ws28xx`, `cortex-a76`) |
| `make rpi5-server` | Cross-compile static ARM64 remote daemon (`rpi5-ws28xx,remote`, `cortex-a76`) |
| `make rpi5-debug` | Cross-compile static debug binary for RPi 5 |
| `make rpi5-gnu` | Cross-compile dynamic glibc release binary (needs `gcc-aarch64-linux-gnu`) |
| `make deploy` | Build `rpi5` and `rsync` to `$(RPI_HOST):$(RPI_DIR)/` |
| `make run` | Run locally on Pi 5, or deploy & execute via `ssh -t` from workstation |
| `make clean` | Remove build artifacts |

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
