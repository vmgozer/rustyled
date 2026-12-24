# TODO: LED Matrix Simulator & Modular Decomposition Plan

> **Status:** Draft — awaiting review before implementation.

## Goal

Decompose [`src/main.rs`](../src/main.rs) into independent, abstracted modules so the exact same animation code renders identically to either:

1. **Physical Raspberry Pi 5 LED strips** (`SPI0`/`SPI1`/`SPI3`/`SPI5` DMA via `spidev`), arranged as a row/column pixel matrix, **or**
2. **A local desktop graphical simulator window** (software-rendered RGB pixel matrix refreshed at the target `50 Hz`).

The Raspberry Pi 5 build stays a **small, statically linked ARM64 binary** (`aarch64-unknown-linux-musl`, `cortex-a76`, `rust-lld`) with **zero GUI dependencies**, and the simulator builds cleanly on Ubuntu 24.04 `x86_64` with **zero extra `-dev` system packages** (via `winit` + `softbuffer` runtime `dlopen`).

## Design Highlights

- **Single crate with feature flags** (`default = ["rpi5"]`, optional `sim`) to keep [`Cargo.toml`](../Cargo.toml), [`Makefile`](../Makefile), `BIN_NAME = rpi5-quad-spi-leds`, and [`.zed/tasks.json`](../.zed/tasks.json) minimal while enforcing clean compile-time separation.
- **Logical display decoupled from physical strips:** Defaults to `144 × 4` (`width = 144` horizontal, `height = 4` vertical), `Horizontal`, `Progressive`, `TopLeft`, `50 Hz`. Supports **fractional strip folding** (e.g., `48 × 3` on a 144-LED strip, `50 × 40` on 4×500 LEDs).
- **Configurable simulator dot appearance:** `--dot-shape square|rounded` (default `rounded`), `--gap-h N` and `--gap-v N` (horizontal/vertical gaps between dots in pixels, default `2`), plus auto-sized cell dimensions (overridable with `--cell-size N`).
- **Runtime brightness with device-appropriate defaults:**
  - `rpi5` backend default: **`48` / `255` (~19%)** — strictly preserves safe bench-testing invariant.
  - `sim` backend default: **`220` / `255` (~86%)** — crisp and vivid on a desktop monitor.
  - Adjustable via `--brightness 0..=255` on both backends, **and live in the simulator window** via `Up`/`Down` or `+`/`-` keys (shown in window title).
- **Four built-in starter patterns** behind the `FrameFiller` trait (leaving a clean seam for a future instruction-sequence pattern engine):
  1. `rainbow` — smooth rainbow wave across the matrix (default)
  2. `matrix-test` — R/G/B/W corner markers + subtle border/grid
  3. `chaser` — single bright pixel with fading trail stepping in physical **strip order** via `MatrixMapper`
  4. `gradient` — 2D X/Y color gradient (red on X, green on Y, gentle breathing blue)
  - Live cycling in the simulator via `N`/`P` (or `Right`/`Left` arrow) keys.

## Architecture Overview

```mermaid
flowchart LR
    CFG["MatrixConfig (layout, wiring, fps)"]
    FILL["FrameFiller (Rainbow / MatrixTest / Chaser / Gradient)"]
    FB["FrameBuffer (width x height Rgb) + MatrixMapper"]
    SPI["Rpi5SpiRenderer (feature: rpi5)"]
    SIM["DisplaySimRenderer (feature: sim)"]

    CFG --> FB
    FILL --> FB
    FB --> SPI
    FB --> SIM
```

*(Future: a configurable instruction-sequence filler plugs straight into `FrameFiller` with no renderer changes.)*

## Proposed Changes

### 1. Package & Feature Configuration — [`Cargo.toml`](../Cargo.toml)

```toml
[features]
default = ["rpi5"]
rpi5 = ["dep:spidev"]
sim = ["dep:winit", "dep:softbuffer"]

[dependencies]
spidev = { version = "0.6", optional = true }
winit = { version = "0.30", optional = true }
softbuffer = { version = "0.4", optional = true }
```

- [ ] Verify exact `winit 0.30` / `softbuffer 0.4` Linux `dlopen` behavior with no `-dev` headers installed.

### 2. Core Framebuffer & Matrix Mapping — `src/framebuffer.rs`

- [ ] `Rgb { r, g, b }` (`BLACK`, `RED`, `GREEN`, `BLUE`, `WHITE`, `scale(brightness: u8)`).
- [ ] `ScanDirection { Horizontal, Vertical }`
- [ ] `WiringOrder { Progressive, Serpentine }`
- [ ] `Origin { TopLeft, TopRight, BottomLeft, BottomRight }`
- [ ] `MatrixConfig` (defaults: `144 × 4`, `num_channels = 4` / `leds_per_channel = 144`, `Horizontal`, `Progressive`, `TopLeft`, `target_fps = 50`).
  - Supports fractional strip folding and validates `width * height <= num_channels * leds_per_channel` for hardware output (trailing physical LEDs remain `Rgb::BLACK`).
- [ ] `FrameBuffer` (`width`, `height`, `pixels: Vec<Rgb>`, `clear`, `set`, `get`, `iter_rows`).
- [ ] `MatrixMapper`:
  - `strip_to_xy(ch_idx, led_idx) -> Option<(usize, usize)>` (folds `global_idx = ch_idx * leds_per_channel + led_idx` across logical matrix using `scan`, `wiring`, `origin`).
  - `xy_to_strip(x, y) -> Option<(usize, usize)>` (used by `chaser` / diagnostics to walk strip order accurately).
- [ ] Unit tests covering `144 × 4`, fractional folding (`48 × 3`, `50 × 40`), `Progressive` vs `Serpentine`, `Horizontal` vs `Vertical`, all 4 `Origin` corners, and trailing LEDs returning `None`.

### 3. Pattern Generator (Frame Filler Layer) — `src/filler/`

- [ ] `src/filler/mod.rs`:
  - `FrameContext { frame_index: u32, elapsed: Duration, dt: Duration, brightness: u8 }`
  - `FrameFiller` trait: `fn name(&self) -> &str; fn fill(&mut self, fb: &mut FrameBuffer, ctx: &FrameContext);`
  - `PatternKind { Rainbow, MatrixTest, Chaser, Gradient }` + `create_filler(kind, mapper)` + `from_str` / `next` / `prev`
  - `hsv_to_rgb(h: u8, s: u8, v: u8) -> Rgb` (exact integer math from existing [`src/main.rs`](../src/main.rs)).
- [ ] `src/filler/rainbow.rs` — matches existing firmware hue animation, scaled by `ctx.brightness`.
- [ ] `src/filler/matrix_test.rs` — R/G/B/W corner markers, faint border, and subtle internal grid.
- [ ] `src/filler/chaser.rs` — bright pixel with fading trail stepping through physical strip order `(ch_idx, led_idx)` via `MatrixMapper`.
- [ ] `src/filler/gradient.rs` — smooth 2D X/Y gradient (red on X, green on Y, slowly breathing blue).

### 4. Output Devices (Frame Renderer Layer) — `src/renderer/`

- [ ] `src/renderer/mod.rs`:
  - `RenderStatus`: `Continue`, `Exit`, `AdjustBrightness(i16)`, `CyclePattern(i8)`.
  - `FrameRenderer` trait: `fn name(&self) -> &str; fn render(&mut self, fb: &FrameBuffer, brightness: u8, pattern_name: &str) -> io::Result<RenderStatus>;`
  - Feature-gated `pub mod spi` (`rpi5`) and `pub mod sim` (`sim`).
- [ ] `src/renderer/spi.rs` (`#[cfg(feature = "rpi5")]`):
  - Preserves all hardware & timing invariants unchanged: `SPI_HZ = 6_400_000`, `BIT_0 = 0xC0`, `BIT_1 = 0xFC`, `RESET_BYTES = 250`, `SPI_MODE_0`, GRB wire order, contiguous `write_all` per channel, concurrent `std::thread::scope` flush.
  - Supports 1–4 channels using `/dev/spidev0.0`, `/dev/spidev1.0`, `/dev/spidev3.0`, `/dev/spidev5.0` (avoids `SPI2`).
  - Uses `MatrixMapper::strip_to_xy` to map each `(ch_idx, led_idx)` from `FrameBuffer` into `tx_buf`; trailing LEDs stay `Rgb::BLACK`.
- [ ] `src/renderer/sim.rs` (`#[cfg(feature = "sim")]`):
  - `DotShape { Square, Rounded }`.
  - `DisplaySimConfig`: `dot_shape`, `gap_h`, `gap_v`, `cell_size: Option<u32>` (auto-computed to fit ~1200×720 comfortably if omitted).
  - `DisplaySimRenderer` using `winit` `EventLoop` + `Window` + `softbuffer::Surface` pumped with `EventLoopExtPumpEvents::pump_app_events(Some(Duration::ZERO), ...)`.
  - Keyboard controls: `Esc` / close → `Exit`, `Up`/`+`/`=` → brightness `+8`, `Down`/`-` → brightness `-8`, `Right`/`N` → next pattern, `Left`/`P` → previous pattern.
  - Updates window title ~2×/s with dimensions, pattern, brightness (`N/255`), and measured FPS.

### 5. Entrypoint, Build Tooling & Docs

- [ ] [`src/main.rs`](../src/main.rs): CLI parser (`std::env::args`, zero extra crates) for `--width`, `--height`, `--channels`, `--leds-per-channel`, `--scan`, `--wiring`, `--origin`, `--fps`, `--pattern`, `--brightness`, `--dot-shape`, `--gap-h`, `--gap-v`, `--cell-size`, `--sim` + unified `50 Hz` frame loop.
- [ ] [`Makefile`](../Makefile): Keep `RPI_HOST ?= rpi5-1` and existing targets intact; extend `check` to include host `sim`; add `sim`, `sim-release`, and `test` (`cargo test --no-default-features`).
- [ ] [`.zed/tasks.json`](../.zed/tasks.json): Add `"run simulator (debug)"` (`make sim`) and `"run unit tests"` (`make test`).
- [ ] [`README.md`](../README.md) & [`AGENTS.md`](../AGENTS.md): Document modular layout, `make sim` / `make test`, feature flags, CLI options, and simulator keyboard shortcuts.

## Verification Plan

### Automated

- [ ] `make test` (`cargo test --no-default-features`): `FrameBuffer` bounds/indexing, `MatrixMapper` (`144 × 4`, fractional folding `48 × 3` / `50 × 40`, `Progressive`/`Serpentine`, `Horizontal`/`Vertical`, all 4 `Origin` corners, trailing LEDs), `hsv_to_rgb`, brightness scaling, and all 4 fillers.
- [ ] `make check`: host `rpi5`, host `sim`, and `aarch64-unknown-linux-musl` `rpi5`.
- [ ] `cargo check --all-features`: verify no feature conflicts.
- [ ] `make rpi5`: confirm static ARM64 binary builds cleanly with zero GUI deps linked and stays ~560 KB.
- [ ] Verify all relative markdown links resolve.

### Manual

- [ ] Run `make sim` on X11 desktop — verify `144 × 4` rounded-dot window opens, animates smoothly at ~50 FPS, and responds to `+`/`-` (brightness), `N`/`P` (patterns), and `Esc` (exit).
- [ ] Test fractional folding and appearance flags:
  - `cargo run --no-default-features --features sim -- --width 48 --height 3 --channels 1 --leds-per-channel 144 --wiring serpentine --pattern chaser`
  - `--dot-shape square --gap-h 1 --gap-v 4`
- [ ] Deploy and run on `rpi5-1` (`make run`) when ready — confirm safe default `48/255` brightness and identical pattern output.
