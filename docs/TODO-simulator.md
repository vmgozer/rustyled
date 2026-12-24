# TODO: LED Matrix Simulator & Modular Decomposition Plan

> **Status:** Draft — awaiting review before implementation.

## Goal

Decompose [`src/main.rs`](../src/main.rs) into independent, abstracted modules so the exact same animation code renders identically to either:

1. **Physical Raspberry Pi 5 LED strips** (`SPI0`/`SPI1`/`SPI3`/`SPI5` DMA via `spidev`), arranged as a row/column pixel matrix, **or**
2. **A local desktop graphical simulator window** (software-rendered RGB pixel matrix refreshed at the target `50 Hz`).

The Raspberry Pi 5 build stays a **small, statically linked ARM64 binary** (`aarch64-unknown-linux-musl`, `cortex-a76`, `rust-lld`) with **zero GUI dependencies**, and the simulator builds cleanly on Ubuntu 24.04 `x86_64` with **zero extra `-dev` system packages** (via `winit` + `softbuffer` runtime `dlopen`).

## Design Highlights

- **Single crate with feature flags** (`default = ["sim"]`, explicit `rpi5-ws28xx` for firmware) to match the natural dev workflow:
  - Develop & simulate locally with plain **`cargo run`** (or `make sim`) — no feature-flag gymnastics.
  - Build RPi 5 firmware via **`make rpi5`** (passes `--no-default-features --features rpi5-ws28xx`), keeping the static ARM64 binary tiny with **zero GUI dependencies**.
  - Native builds directly on the Pi use `cargo build --release --no-default-features --features rpi5-ws28xx`.
- **Hardware renderer named for controller + strip (`rpi5_ws28xx`):** SPI is only the transport mechanism — naming the backend `rpi5_ws28xx` leaves clean room under `src/renderer/` for future controller/strip combinations (e.g., APA102/SK9822, Art-Net/sACN/DDP, or other boards).
- **Rendering sequencer (`src/sequencer.rs`):** Composes patterns into timed playlists:
  - Repeat each step **`N` times** or **infinitely**, with configurable **fractional-second delay** between repeats (e.g., `0.25s`, `1.5s`).
  - Optional **transition fill** before moving to the next pattern — e.g., all pixels dark (`Rgb::BLACK`), a provided solid `Rgb` color, or any `FrameFiller` — held for a configurable fractional-second duration.
  - Run the entire pattern list **once**, **`N` times**, or **infinitely**.
- **Logical display decoupled from physical strips:** Defaults to `144 × 4` (`width = 144` horizontal, `height = 4` vertical), `Horizontal`, `Progressive`, `TopLeft`, `50 Hz`. Supports **fractional strip folding** (e.g., `48 × 3` on a 144-LED strip, `50 × 40` on 4×500 LEDs).
- **Configurable simulator dot appearance:** `--dot-shape square|rounded` (default `rounded`), `--gap-h N` and `--gap-v N` (horizontal/vertical gaps between dots in pixels, default `2`), plus auto-sized cell dimensions (overridable with `--cell-size N`).
- **Runtime brightness with device-appropriate defaults:**
  - `rpi5` backend default: **`48` / `255` (~19%)** — strictly preserves safe bench-testing invariant.
  - `sim` backend default: **`220` / `255` (~86%)** — crisp and vivid on a desktop monitor.
  - Adjustable via `--brightness 0..=255` on both backends, **and live in the simulator window** via `Up`/`Down` or `+`/`-` keys (shown in window title).
- **Five built-in starter patterns** (+ `solid` fill) behind the `FrameFiller` trait (leaving a clean seam for a future external/config-driven sequence loader):
  1. `rainbow` — smooth rainbow wave across the matrix (default)
  2. `matrix-test` — R/G/B/W corner markers + subtle border/grid
  3. `chaser` — single bright pixel with fading trail stepping in physical **strip order** via `MatrixMapper`
  4. `gradient` — 2D X/Y color gradient (red on X, green on Y, gentle breathing blue)
  5. `solid` — uniform color fill (defaults to `Rgb::BLACK`, used directly or as a sequencer transition fill)
  6. `interactive` — keyboard-interactive diagnostic filler (X/Y range prompt, arrow-key pixel navigation, live RGB & HSV input with side-by-side readout)
  - Live cycling in the simulator via `N`/`P` keys (and `Right`/`Left` arrow keys in non-interactive patterns).

## Architecture Overview

```mermaid
flowchart LR
    CFG["MatrixConfig (dims, layout, wiring, fps)"]
    SEQ["PatternSequencer (repeat, delay, fill, list loop)"]
    FILL["FrameFiller (Rainbow / MatrixTest / Chaser / Gradient / Solid / Interactive)"]
    FB["FrameBuffer (width x height Rgb) + MatrixMapper"]
    HW["Rpi5Ws28xxRenderer (feature: rpi5-ws28xx)"]
    SIM["DisplaySimRenderer (feature: sim)"]

    CFG --> FB
    CFG -.->|"dims / MatrixMapper"| FILL
    SEQ --> FILL
    FILL --> FB
    FB --> HW
    FB --> SIM
```

> **Dependency note:** Logical 2D patterns (`Rainbow`, `Gradient`, `MatrixTest`, `Solid`) read `fb.width()` and `fb.height()` directly from `FrameBuffer` and stay ignorant of physical strip wiring. Only strip-order diagnostic patterns (like `Chaser`) also take `MatrixMapper` (derived from `MatrixConfig`) to step through `(ch_idx, led_idx)`.

*(Future hardware backends — e.g., other controllers or strip protocols — implement `FrameRenderer` alongside `rpi5_ws28xx.rs` and `sim.rs`. Future sequence file loaders feed `PatternSequencer` with no filler or renderer changes.)*

## Proposed Changes

### 1. Package & Feature Configuration — [`Cargo.toml`](../Cargo.toml)

```toml
[features]
default = ["sim"]
sim = ["dep:winit", "dep:softbuffer"]
rpi5-ws28xx = ["dep:spidev"]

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
  - `hsv_to_rgb(h: u8, s: u8, v: u8) -> Rgb` (exact integer math from existing [`src/main.rs`](../src/main.rs)) + `rgb_to_hsv(rgb: Rgb) -> (u8, u8, u8)` for side-by-side diagnostic readouts.
- [ ] `src/filler/rainbow.rs` — matches existing firmware hue animation, scaled by `ctx.brightness`.
- [ ] `src/filler/matrix_test.rs` — R/G/B/W corner markers, faint border, and subtle internal grid.
- [ ] `src/filler/chaser.rs` — bright pixel with fading trail stepping through physical strip order `(ch_idx, led_idx)` via `MatrixMapper`.
- [ ] `src/filler/gradient.rs` — smooth 2D X/Y gradient (red on X, green on Y, slowly breathing blue).
- [ ] `src/filler/solid.rs` — fills the entire `FrameBuffer` with a uniform `Rgb` color (all dark `Rgb::BLACK` or caller-specified color, scaled by `ctx.brightness`).
- [ ] `src/filler/interactive.rs` — keyboard-interactive diagnostic filler (works on both desktop simulator and headless RPi 5 over SSH):
  - **Terminal command prompt** (non-blocking reader thread sending commands over `std::sync::mpsc` so the `50 Hz` loop never stalls):
    - `x <start>[..<end>]` / `y <start>[..<end>]` — select a single pixel or rectangular `(X, Y)` range
    - `rgb <r> <g> <b>` — set active color in RGB (`0..=255`) for hardware/sub-pixel/wire-order checks
    - `hsv <h> <s> <v>` — set active color in HSV (`0..=255`, matching `hsv_to_rgb`) for intuitive color/brightness tuning
    - `clear` / `all` / `status` / `quit`
  - **Pixel navigation:** Arrow keys (`Left`/`Right`/`Up`/`Down`) move the lit cursor `(x, y)` inside the matrix (in the simulator window, leaving `N`/`P` for pattern cycling and `+`/`-` for brightness so keys never collide).
  - **Live readout:** Prints active `(X-range, Y-range)`, physical strip coordinate `(ch, led)` via `MatrixMapper`, and **both** `RGB(r,g,b)` and `HSV(h,s,v)` side-by-side to help inspect dead pixels and learn HSV↔RGB mapping.
  - Unit tests for command parsing (`x 0..47`, `y 2`, `rgb 255 0 0`, `hsv 85 255 48`, bounds clamping, and RGB↔HSV round-trip sanity).

#### RGB vs HSV in Practice (Diagnostic & Tuning Reference)

| Goal | Use | Why |
| :--- | :--- | :--- |
| **Dead sub-pixel / wiring-order checks** | **RGB** `(r, g, b)` | Maps 1:1 to the 3 physical LED dies. `rgb 255 0 0` lights *only* red — immediately catches GRB vs RGB swaps or a dead diode. |
| **Choosing & tuning colors / brightness** | **HSV** `(h, s, v)` | Decouples *color* (`H`), *purity* (`S`), and *brightness* (`V`). Dimming orange in RGB requires scaling all 3 channels; in HSV you only adjust `V`. |

Quick **`0..=255`** HSV cheat sheet (matching `hsv_to_rgb`):

- **`H` (Hue):** `0` Red · `21` Orange · `43` Yellow · `85` Green · `128` Cyan · `170` Blue · `213` Magenta · `255` Red
- **`S` (Saturation):** `255` pure vivid · `128` pastel · `0` white/gray (ignores `H`)
- **`V` (Value / brightness):** `0` off · **`48`** safe bench (~19%) · `128` half · `220` vivid sim preview · `255` max power

> **Tip:** In `interactive` mode, try `hsv 21 255 48` (dim orange), then tweak only `V` (`hsv 21 255 120`), then only `S` (`hsv 21 120 48`). Seeing the equivalent `RGB(...)` printed alongside every command builds intuition quickly.

### 4. Rendering Sequencer — `src/sequencer.rs`

- [ ] `pub enum RepeatCount { Times(usize), Infinite }`
- [ ] `pub struct TransitionFill`:
  - `fill: FillSpec` (`Color(Rgb)` e.g. `Rgb::BLACK`, or `Pattern(PatternKind)`)
  - `duration: Duration` (fractional seconds supported via `Duration::from_secs_f64`)
- [ ] `pub struct SequenceStep`:
  - `pattern: PatternKind`
  - `duration: Duration` (how long one playback of the pattern runs; fractional seconds supported)
  - `repeat: RepeatCount` (repeat this pattern `N` times or infinitely)
  - `delay: Duration` (pause between repeats; fractional seconds supported)
  - `transition_fill: Option<TransitionFill>` (optional dark/solid/pattern fill before advancing to the next pattern)
- [ ] `pub struct PatternSequence`:
  - `steps: Vec<SequenceStep>`
  - `loop_mode: RepeatCount` (`Times(1)` = run list once, `Times(N)` = `N` times, `Infinite` = forever)
- [ ] `pub struct PatternSequencer`:
  - Stateful state machine (`Playing`, `Delay`, `TransitionFill`, `Finished`) driven by elapsed frame time (`ctx.elapsed` / `ctx.dt`).
  - Wraps active `Box<dyn FrameFiller>` so the main loop only calls `sequencer.fill(&mut fb, &ctx)` and checks `sequencer.is_finished()`.
  - Passing a single `--pattern <name>` creates a convenient 1-step `Infinite` sequence.
- [ ] Unit tests using synthetic `Duration` steps (no `thread::sleep`) covering:
  - fractional-second `duration`, `delay`, and `transition_fill`
  - per-step `Times(N)` vs `Infinite`
  - transition fill (`Rgb::BLACK` and solid custom color) inserted before the next pattern
  - list-level `Once` (`Times(1)`), `Times(N)`, and `Infinite` termination/wrap behavior

### 5. Output Devices (Frame Renderer Layer) — `src/renderer/`

- [ ] `src/renderer/mod.rs`:
  - `RenderStatus`: `Continue`, `Exit`, `AdjustBrightness(i16)`, `CyclePattern(i8)`.
  - `FrameRenderer` trait: `fn name(&self) -> &str; fn render(&mut self, fb: &FrameBuffer, brightness: u8, pattern_name: &str) -> io::Result<RenderStatus>;`
  - Feature-gated `pub mod rpi5_ws28xx` (`rpi5-ws28xx`) and `pub mod sim` (`sim`).
- [ ] `src/renderer/rpi5_ws28xx.rs` (`#[cfg(feature = "rpi5-ws28xx")]`):
  - `Rpi5Ws28xxRenderer` — hardware backend for Raspberry Pi 5 driving WS2811/WS2812B strips over `spidev`.
  - Preserves all hardware & timing invariants unchanged: `SPI_HZ = 6_400_000`, `BIT_0 = 0xC0`, `BIT_1 = 0xFC`, `RESET_BYTES = 250`, `SPI_MODE_0`, GRB wire order, contiguous `write_all` per channel, concurrent `std::thread::scope` flush.
  - Supports 1–4 channels using `/dev/spidev0.0`, `/dev/spidev1.0`, `/dev/spidev3.0`, `/dev/spidev5.0` (avoids `SPI2`).
  - Uses `MatrixMapper::strip_to_xy` to map each `(ch_idx, led_idx)` from `FrameBuffer` into `tx_buf`; trailing LEDs stay `Rgb::BLACK`.
- [ ] `src/renderer/sim.rs` (`#[cfg(feature = "sim")]`):
  - `DotShape { Square, Rounded }`.
  - `DisplaySimConfig`: `dot_shape`, `gap_h`, `gap_v`, `cell_size: Option<u32>` (auto-computed to fit ~1200×720 comfortably if omitted).
  - `DisplaySimRenderer` using `winit` `EventLoop` + `Window` + `softbuffer::Surface` pumped with `EventLoopExtPumpEvents::pump_app_events(Some(Duration::ZERO), ...)`.
  - Keyboard controls: `Esc` / close → `Exit`, `Up`/`+`/`=` → brightness `+8`, `Down`/`-` → brightness `-8`, `N`/`P` → next/previous pattern (`Left`/`Right`/`Up`/`Down` navigate `(x, y)` cursor when `interactive` pattern is active).
  - Updates window title ~2×/s with dimensions, pattern, brightness (`N/255`), and measured FPS.

### 6. Entrypoint, Build Tooling & Docs

- [ ] [`src/main.rs`](../src/main.rs): CLI parser (`std::env::args`, zero extra crates) for `--width`, `--height`, `--channels`, `--leds-per-channel`, `--scan`, `--wiring`, `--origin`, `--fps`, `--pattern`, `--brightness`, `--dot-shape`, `--gap-h`, `--gap-v`, `--cell-size`, `--sim`, plus sequencer flags (`--duration`, `--repeat`, `--delay`, `--fill-color`, `--fill-duration`, `--loop`) + unified `50 Hz` frame loop.
- [ ] [`Makefile`](../Makefile): Keep `RPI_HOST ?= rpi5-1` and add automatic host/board detection:
  - Detect `HOST_ARCH := $(shell uname -m)` and `RPI_MODEL := $(shell tr -d '\0' < /proc/device-tree/model 2>/dev/null || true)`.
  - On a **Raspberry Pi 5** (`RPI_MODEL` matches `Raspberry Pi 5`): `build` / `run` auto-select native `rpi5-ws28xx` (`--no-default-features --features rpi5-ws28xx`) and execute locally without SSH.
  - On a **dev workstation** (e.g., `x86_64`): `build` / `sim` auto-select `sim` (default feature), `rpi5` / `rpi5-debug` cross-compile static `aarch64-unknown-linux-musl` with `--no-default-features --features rpi5-ws28xx`, and `deploy` / `run` rsync + SSH to `$(RPI_HOST)`.
  - Add `info` (prints detected arch, board model, and selected mode), `sim`, `sim-release`, and `test` (`cargo test --no-default-features`); allow explicit override (e.g., `MODE=sim` / `MODE=rpi5-ws28xx`).
  - Extend `check` to cover host `sim`, host `rpi5-ws28xx`, and musl `rpi5-ws28xx`.
- [ ] [`.zed/tasks.json`](../.zed/tasks.json): Add `"run simulator (debug)"` (`make sim`) and `"run unit tests"` (`make test`).
- [ ] [`README.md`](../README.md) & [`AGENTS.md`](../AGENTS.md): Document modular layout (`framebuffer`, `filler`, `sequencer`, `renderer/rpi5_ws28xx`, `renderer/sim`), `default = ["sim"]`, `make sim` / `make rpi5` / `make test`, the native-on-Pi `--no-default-features --features rpi5-ws28xx` command, CLI options, and simulator keyboard shortcuts.

## Verification Plan

### Automated

- [ ] `make test` (`cargo test --no-default-features`): `FrameBuffer` bounds/indexing, `MatrixMapper` (`144 × 4`, fractional folding `48 × 3` / `50 × 40`, `Progressive`/`Serpentine`, `Horizontal`/`Vertical`, all 4 `Origin` corners, trailing LEDs), `hsv_to_rgb` / `rgb_to_hsv`, brightness scaling, all 6 fillers (incl. `solid` and `interactive` command parsing), and `PatternSequencer` timing/repeat/delay/fill/loop state machine.
- [ ] `make check`: host `sim` (default), host `rpi5-ws28xx`, and `aarch64-unknown-linux-musl` `rpi5-ws28xx`.
- [ ] `cargo check --all-features`: verify no feature conflicts.
- [ ] `make rpi5`: confirm static ARM64 binary builds cleanly with zero GUI deps linked and stays ~560 KB.
- [ ] Verify all relative markdown links resolve.

### Manual

- [ ] Run `cargo run` (or `make sim`) on X11 desktop — verify `144 × 4` rounded-dot window opens, animates smoothly at ~50 FPS, and responds to `+`/`-` (brightness), `N`/`P` (patterns), and `Esc` (exit).
- [ ] Test fractional folding and appearance flags:
  - `cargo run -- --width 48 --height 3 --channels 1 --leds-per-channel 144 --wiring serpentine --pattern chaser`
  - `cargo run -- --dot-shape square --gap-h 1 --gap-v 4`
- [ ] Deploy and run on `rpi5-1` (`make run`) when ready — confirm safe default `48/255` brightness and identical pattern output.
