# AGENTS.md

Repository conventions and preferences for AI agents working in this project.

## GitHub Markdown Rendering Preferences

Assume documentation is viewed on **GitHub** and previewed locally via **`gh markdown-preview`** (configured in `.zed/tasks.json` as `preview markdown (gh)` — do not optimize away GitHub features for Zed's built-in preview).

- **Math & formulas:** Use native GitHub LaTeX (`$...$` inline, `$$...$$` display blocks) rather than converting formulas into images/SVGs.
- **Diagrams (architecture, block, flow, schematics & timing waveforms):** Default to **hand-crafted standalone SVGs** under `docs/images/` instead of embedded `mermaid` blocks for any diagram with multiple groups, parallel paths, or cross-edges (Mermaid auto-layout routinely produces misaligned boxes and tangled lines):
  - Keep grid-aligned boxes, straight orthogonal lines, consistent spacing, and an explicit `viewBox` — expand the `viewBox` rather than squeezing elements.
  - Leave generous corridors (`80–120 px` between major columns, `45–65 px` between stacked rows) and dedicate a separate horizontal/vertical lane to each crossing bus.
  - Pull `marker-end` arrow endpoints back `~4 px` from target box borders so arrowhead tips don't press into strokes.
  - **No filled label pills over lines:** Place line labels directly above (`6–8 px` clear) or below (`12–16 px` clear) unobstructed horizontal segments so dashes are never erased and text never crosses lines or container borders.
  - Check that every centered label's estimated width stays strictly inside its corridor (never overlapping a parent box border).
  - Use dashed/distinct-color borders to mark deferred/future-phase modules, with a matching legend entry.
  - Use a light card background (`#ffffff` with subtle `#d0d7de` border) so diagrams stay legible on both GitHub Light and Dark themes.
  - Validate every new or edited SVG as well-formed XML (`xml.etree.ElementTree.parse`).
- **Mermaid (restricted):** Use fenced `mermaid` blocks **only** for trivial single-row/linear flows (roughly ≤5 boxes, no nested subgraphs or crossing edges). When in doubt, use SVG.
- **Avoid:** ASCII art diagrams and PlantUML (not natively rendered by GitHub).
- **Links:** Link directly to source files (e.g., `src/main.rs`, `Cargo.toml`) instead of duplicating code in markdown, and verify all relative links resolve after doc edits.

## Build, Cross-Compile & Verification

- **Check (all targets/features):** `make check` runs `cargo check` for `sim`, `rpi5-ws28xx` (host), `--all-features`, and `aarch64-unknown-linux-musl` (`--no-default-features --features rpi5-ws28xx`).
- **Unit tests:** `make test` runs `cargo test --no-default-features` (no hardware or display needed).
- **Desktop simulator (default feature):** `cargo run` or `make sim` runs the `winit` + `softbuffer` LED matrix simulator.
- **Release build (RPi 5):** `make rpi5` cross-compiles a static ARM64 binary tuned for `cortex-a76` using Rust's bundled `rust-lld` with `--no-default-features --features rpi5-ws28xx` (no GUI deps, no external C cross-compiler).
- **No local hardware:** The development host has no `/dev/spidev*` devices — do not attempt to run the `rpi5-ws28xx` binary locally; only build/check it.
- **Safe bench brightness:** Keep the default `rpi5-ws28xx` brightness conservative (`DEFAULT_BRIGHTNESS = 48` / 255, ~19% in `src/renderer/rpi5_ws28xx.rs`). Simulator default is `220/255` in `src/renderer/sim.rs`.

## Hardware & Timing Invariants

Do not silently change these values when refactoring `src/renderer/rpi5_ws28xx.rs` or hardware docs:

- **SPI clock & encoding:** `SPI_HZ = 6_400_000` (`156.25 ns`/bit → `1.25 µs`/byte = `800 kHz` LED rate), `BIT_0 = 0xC0` (`0xE0` tuning if an `ADuM1201ARZ` batch shrinks `'0'` pulses), `BIT_1 = 0xFC`, `RESET_BYTES = 250` (`312.5 µs` LOW > `280 µs` latch spec).
- **Contiguous DMA buffer:** Each 500-LED channel sends `12,250` bytes in a single write, which exceeds Linux's default `4096`-byte `spidev.bufsiz`. RPi 5 requires `spidev.bufsiz=65536` in `/boot/firmware/cmdline.txt`.
- **Safe bench brightness:** Keep the `rpi5-ws28xx` default brightness conservative (`48/255`, ~19%) for safe bench testing.
- **Hardware backend naming:** Name hardware renderers for controller + strip protocol (`src/renderer/rpi5_ws28xx.rs`, feature `rpi5-ws28xx`), not the transport (`spi`).
- **RPi 5 pin mapping:** Avoid `SPI2` (`GPIO 2`/`3`) due to fixed `1.8 kΩ` I2C pull-ups. Use `SPI0`, `SPI1`, `SPI3`, and `SPI5`.
- **ADuM1201 routing & isolation:** Channel directions are reversed relative to ISO7721 — feed MOSI into `VIB` (Pin 3) → `VOB` (Pin 6), tie unused `VIA` (Pin 7) directly to `GND2`, leave `VOA` (Pin 2) unconnected (`NC`), and **never bridge `GND1` and `GND2`**.

## Configuration & Hygiene

- **Binary / crate name:** `rpi5-quad-spi-leds` (kept aligned across `Cargo.toml`, `Makefile`, and `.zed/tasks.json`).
- **Deploy overrides:** Keep machine-specific `RPI_HOST` / `RPI_DIR` overrides in an untracked `Makefile.local`, not committed in `Makefile`.
- **Config isolation:** Keep `serde` / `toml` confined to `src/config.rs` so core modules remain serializer-agnostic (swapping TOML for JSON/YAML only touches `src/config.rs`). Precedence is always `defaults → config file → CLI flags`.
- **Do not commit:** `target/`, build outputs, `secrets/`, `logs/`, or SSH keys/secrets.
- **Checkpoint commits:** End every checkpoint commit message with a `Resume entrypoint: <prompt>` trailer describing the exact next step so a future session can resume via `"resume from the last checkpoint"` (or a specific commit ID).

## Canonical Docs

- **`docs/rpi-led-schematics-latex.md`** is the canonical Rev 4 single-channel hardware reference (linked from `README.md` and `docs/README.md`).
- **`docs/rpi-led-schematics.md`** and **`docs/images/r0-damping-formulas.svg`** are intentionally kept for non-LaTeX rendering / potential future doc-builder output (e.g., PDF). Do not delete them unless asked.

## Pre-Edit Verification Checklist

- **Rust changes:** Run `make test && make check && make rpi5`.
- **Doc / SVG changes:** Validate every edited SVG with `xml.etree.ElementTree.parse` and verify all relative markdown links resolve.
