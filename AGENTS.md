# AGENTS.md

Repository conventions and preferences for AI agents working in this project.

## GitHub Markdown Rendering Preferences

Assume documentation is viewed on **GitHub** and previewed locally via **`gh markdown-preview`** (configured in `.zed/tasks.json` as `preview markdown (gh)` — do not optimize away GitHub features for Zed's built-in preview).

- **Math & formulas:** Use native GitHub LaTeX (`$...$` inline, `$$...$$` display blocks) rather than converting formulas into images/SVGs.
- **Complex block diagrams, schematics & timing waveforms:** Prefer **hand-crafted standalone SVGs** under `docs/images/` over embedded `mermaid` blocks:
  - Keep grid-aligned boxes, straight orthogonal lines, consistent spacing, and an explicit `viewBox`.
  - Use a light card background (`#ffffff` with subtle `#d0d7de` border) so diagrams stay legible on both GitHub Light and Dark themes.
  - Validate every new or edited SVG as well-formed XML (`xml.etree.ElementTree.parse`).
- **Simple flow/sequence/state diagrams:** Embedded fenced `mermaid` blocks are fine only when auto-layout stays aligned and readable.
- **Avoid:** ASCII art diagrams and PlantUML (not natively rendered by GitHub).
- **Links:** Link directly to source files (e.g., `src/main.rs`, `Cargo.toml`) instead of duplicating code in markdown, and verify all relative links resolve after doc edits.

## Build, Cross-Compile & Verification

- **Check (host + RPi 5):** `make check` runs `cargo check` for both `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-musl`.
- **Release build (RPi 5):** `make rpi5` cross-compiles a static ARM64 binary tuned for `cortex-a76` using Rust's bundled `rust-lld` (no external C cross-compiler needed).
- **No local hardware:** The development host has no `/dev/spidev*` devices — do not attempt to run the LED binary locally; only build/check it.

## Hardware & Timing Invariants

Do not silently change these values when refactoring `src/main.rs` or hardware docs:

- **SPI clock & encoding:** `SPI_HZ = 6_400_000` (`156.25 ns`/bit → `1.25 µs`/byte = `800 kHz` LED rate), `BIT_0 = 0xC0` (`0xE0` tuning if an `ADuM1201ARZ` batch shrinks `'0'` pulses), `BIT_1 = 0xFC`, `RESET_BYTES = 250` (`312.5 µs` LOW > `280 µs` latch spec).
- **Contiguous DMA buffer:** Each 500-LED channel sends `12,250` bytes in a single write, which exceeds Linux's default `4096`-byte `spidev.bufsiz`. RPi 5 requires `spidev.bufsiz=65536` in `/boot/firmware/cmdline.txt`.
- **Safe bench brightness:** Keep the default demo HSV value conservative (`48/255`, ~19%) for safe bench testing.
- **RPi 5 pin mapping:** Avoid `SPI2` (`GPIO 2`/`3`) due to fixed `1.8 kΩ` I2C pull-ups. Use `SPI0`, `SPI1`, `SPI3`, and `SPI5`.
- **ADuM1201 routing & isolation:** Channel directions are reversed relative to ISO7721 — feed MOSI into `VIB` (Pin 3) → `VOB` (Pin 6), tie unused `VIA` (Pin 7) directly to `GND2`, leave `VOA` (Pin 2) unconnected (`NC`), and **never bridge `GND1` and `GND2`**.

## Configuration & Hygiene

- **Binary / crate name:** `rpi5-quad-spi-leds` (kept aligned across `Cargo.toml`, `Makefile`, and `.zed/tasks.json`).
- **Deploy overrides:** Keep machine-specific `RPI_HOST` / `RPI_DIR` overrides in an untracked `Makefile.local`, not committed in `Makefile`.
- **Do not commit:** `target/`, build outputs, or SSH keys/secrets.

## Canonical Docs

- **`docs/rpi-led-schematics-latex.md`** is the canonical Rev 4 single-channel hardware reference (linked from `README.md` and `docs/README.md`).
- **`docs/rpi-led-schematics.md`** and **`docs/images/r0-damping-formulas.svg`** are intentionally kept for non-LaTeX rendering / potential future doc-builder output (e.g., PDF). Do not delete them unless asked.

## Pre-Edit Verification Checklist

- **Rust changes:** Run `make check && make rpi5`.
- **Doc / SVG changes:** Validate every edited SVG with `xml.etree.ElementTree.parse` and verify all relative markdown links resolve.
