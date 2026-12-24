//! Keyboard-interactive diagnostic filler for dead-pixel inspection and RGB/HSV tuning.
//!
//! Spawns a non-blocking stdin reader thread so the 50 Hz render loop never stalls,
//! and supports live keyboard controls forwarded from the simulator window:
//! - `Arrows`: move `(x, y)` cursor
//! - `m` / `M`: toggle `RGB` vs `HSV` control mode
//! - In **RGB** mode: `r`/`g`/`b` (`+16`), `Shift+R/G/B` (`-16`)
//! - In **HSV** mode: `r`/`g`/`b` cycle Hue families (R/O/Y, G/C, B/M),
//!   `Shift+Left`/`Right` adjust `V` (Value), `Shift+Up`/`Down` adjust `S` (Saturation)

use super::{hsv_to_rgb, rgb_to_hsv, ColorKey, FillerEvent, FrameContext, FrameFiller};
use crate::framebuffer::{FrameBuffer, MatrixMapper, Rgb};
use std::io::{self, BufRead, Write};
use std::sync::mpsc::{self, Receiver};
use std::thread;

const COLOR_STEP: i16 = 16;

// Hue family stops (0..=255 scale matching `hsv_to_rgb`)
const RED_HUES: [u8; 3] = [0, 21, 43]; // Red, Orange, Yellow
const GREEN_HUES: [u8; 2] = [86, 128]; // Green, Cyan
const BLUE_HUES: [u8; 2] = [172, 213]; // Blue, Magenta

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    Rgb,
    Hsv,
}

impl ColorMode {
    fn label(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::Hsv => "HSV",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractiveCmd {
    SetXRange(usize, usize),
    SetYRange(usize, usize),
    SetRgb(Rgb),
    SetHsv(u8, u8, u8),
    SelectAll,
    Clear,
    Status,
    Help,
    Quit,
}

/// Parses a single `start` or inclusive `start..end` integer range.
pub fn parse_range(token: &str) -> Result<(usize, usize), String> {
    if let Some((a, b)) = token.split_once("..") {
        let start: usize = a
            .trim()
            .parse()
            .map_err(|_| format!("invalid range start '{a}'"))?;
        let end: usize = b
            .trim()
            .parse()
            .map_err(|_| format!("invalid range end '{b}'"))?;
        if start <= end {
            Ok((start, end))
        } else {
            Ok((end, start))
        }
    } else {
        let v: usize = token
            .trim()
            .parse()
            .map_err(|_| format!("invalid coordinate '{token}'"))?;
        Ok((v, v))
    }
}

/// Parses one interactive console line into an `InteractiveCmd`.
pub fn parse_command(line: &str) -> Result<Option<InteractiveCmd>, String> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.is_empty() {
        return Ok(None);
    }

    match parts[0].to_ascii_lowercase().as_str() {
        "x" if parts.len() == 2 => {
            let (a, b) = parse_range(parts[1])?;
            Ok(Some(InteractiveCmd::SetXRange(a, b)))
        }
        "y" if parts.len() == 2 => {
            let (a, b) = parse_range(parts[1])?;
            Ok(Some(InteractiveCmd::SetYRange(a, b)))
        }
        "rgb" if parts.len() == 4 => {
            let r: u8 = parts[1].parse().map_err(|_| "r must be 0..=255")?;
            let g: u8 = parts[2].parse().map_err(|_| "g must be 0..=255")?;
            let b: u8 = parts[3].parse().map_err(|_| "b must be 0..=255")?;
            Ok(Some(InteractiveCmd::SetRgb(Rgb::new(r, g, b))))
        }
        "hsv" if parts.len() == 4 => {
            let h: u8 = parts[1].parse().map_err(|_| "h must be 0..=255")?;
            let s: u8 = parts[2].parse().map_err(|_| "s must be 0..=255")?;
            let v: u8 = parts[3].parse().map_err(|_| "v must be 0..=255")?;
            Ok(Some(InteractiveCmd::SetHsv(h, s, v)))
        }
        "all" => Ok(Some(InteractiveCmd::SelectAll)),
        "clear" | "off" => Ok(Some(InteractiveCmd::Clear)),
        "status" | "info" => Ok(Some(InteractiveCmd::Status)),
        "help" | "?" => Ok(Some(InteractiveCmd::Help)),
        "quit" | "exit" | "q" => Ok(Some(InteractiveCmd::Quit)),
        _ => Err(format!(
            "unrecognized command '{line}' (type 'help' for commands)"
        )),
    }
}

fn cycle_hue_group(current: u8, group: &[u8], reverse: bool) -> u8 {
    if let Some(pos) = group.iter().position(|&h| h == current) {
        let len = group.len() as isize;
        let step = if reverse { -1 } else { 1 };
        group[(pos as isize + step).rem_euclid(len) as usize]
    } else if reverse {
        *group.last().unwrap_or(&0)
    } else {
        *group.first().unwrap_or(&0)
    }
}

pub struct InteractiveFiller {
    mapper: MatrixMapper,
    x_range: (usize, usize),
    y_range: (usize, usize),
    color_mode: ColorMode,
    color: Rgb,
    /// Preserved separately so dropping `V` to 0 doesn't lose `H`/`S`.
    hsv: (u8, u8, u8),
    enabled: bool,
    quit: bool,
    rx: Receiver<String>,
}

impl InteractiveFiller {
    pub fn new(mapper: MatrixMapper) -> Self {
        let (tx, rx) = mpsc::channel::<String>();
        let _ = thread::Builder::new()
            .name("interactive-stdin".into())
            .spawn(move || {
                let stdin = io::stdin();
                for line in stdin.lock().lines() {
                    match line {
                        Ok(l) => {
                            if tx.send(l).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });

        let filler = Self {
            mapper,
            x_range: (0, 0),
            y_range: (0, 0),
            color_mode: ColorMode::Rgb,
            color: Rgb::WHITE,
            hsv: (0, 0, 255),
            enabled: true,
            quit: false,
            rx,
        };
        filler.print_help();
        filler.print_status();
        filler
    }

    fn clamp_x(&self, v: usize) -> usize {
        v.min(self.mapper.width().saturating_sub(1))
    }

    fn clamp_y(&self, v: usize) -> usize {
        v.min(self.mapper.height().saturating_sub(1))
    }

    fn apply_cmd(&mut self, cmd: InteractiveCmd) {
        match cmd {
            InteractiveCmd::SetXRange(a, b) => {
                self.x_range = (self.clamp_x(a), self.clamp_x(b));
                self.enabled = true;
                self.print_status();
            }
            InteractiveCmd::SetYRange(a, b) => {
                self.y_range = (self.clamp_y(a), self.clamp_y(b));
                self.enabled = true;
                self.print_status();
            }
            InteractiveCmd::SetRgb(rgb) => {
                self.color_mode = ColorMode::Rgb;
                self.color = rgb;
                self.hsv = rgb_to_hsv(rgb);
                self.enabled = true;
                self.print_status();
            }
            InteractiveCmd::SetHsv(h, s, v) => {
                self.color_mode = ColorMode::Hsv;
                self.hsv = (h, s, v);
                self.color = hsv_to_rgb(h, s, v);
                self.enabled = true;
                self.print_status();
            }
            InteractiveCmd::SelectAll => {
                self.x_range = (0, self.mapper.width().saturating_sub(1));
                self.y_range = (0, self.mapper.height().saturating_sub(1));
                self.enabled = true;
                self.print_status();
            }
            InteractiveCmd::Clear => {
                self.enabled = false;
                println!("[interactive] cleared (all pixels off)");
            }
            InteractiveCmd::Status => self.print_status(),
            InteractiveCmd::Help => self.print_help(),
            InteractiveCmd::Quit => {
                self.quit = true;
            }
        }
    }

    fn apply_color_key(&mut self, key: ColorKey, shift: bool) {
        match self.color_mode {
            ColorMode::Rgb => {
                let delta = if shift { -COLOR_STEP } else { COLOR_STEP };
                match key {
                    ColorKey::R => {
                        self.color.r = (self.color.r as i16 + delta).clamp(0, 255) as u8;
                    }
                    ColorKey::G => {
                        self.color.g = (self.color.g as i16 + delta).clamp(0, 255) as u8;
                    }
                    ColorKey::B => {
                        self.color.b = (self.color.b as i16 + delta).clamp(0, 255) as u8;
                    }
                }
                self.hsv = rgb_to_hsv(self.color);
            }
            ColorMode::Hsv => {
                let group: &[u8] = match key {
                    ColorKey::R => &RED_HUES,
                    ColorKey::G => &GREEN_HUES,
                    ColorKey::B => &BLUE_HUES,
                };
                // If starting from white/gray (no visible hue yet), land on the family's base hue
                if self.hsv.1 == 0 {
                    self.hsv.0 = if shift {
                        *group.last().unwrap_or(&0)
                    } else {
                        *group.first().unwrap_or(&0)
                    };
                    self.hsv.1 = 255;
                } else {
                    self.hsv.0 = cycle_hue_group(self.hsv.0, group, shift);
                }
                if self.hsv.2 == 0 {
                    self.hsv.2 = 255;
                }
                self.color = hsv_to_rgb(self.hsv.0, self.hsv.1, self.hsv.2);
            }
        }
        self.enabled = true;
        self.print_status();
    }

    fn print_help(&self) {
        println!("[interactive] Terminal commands:");
        println!("  x <n> | x <a>..<b>    select X pixel or range");
        println!("  y <n> | y <a>..<b>    select Y pixel or range");
        println!("  rgb <r> <g> <b>       set color in RGB (0..=255) for diode/wire-order checks");
        println!("  hsv <h> <s> <v>       set color in HSV (0..=255) for intuitive color/brightness");
        println!("  all | clear | status | help | quit");
        println!("[interactive] Simulator keys:");
        println!("  Arrows                move (x, y) cursor");
        println!("  m                     toggle RGB / HSV mode");
        println!("  RGB mode: r/g/b       +16 channel (Shift+R/G/B = -16)");
        println!("  HSV mode: r/g/b       cycle Hue (R/O/Y, G/C, B/M; Shift reverses)");
        println!("  HSV mode: Shift+L/R   decrease / increase V (Value)");
        println!("  HSV mode: Shift+U/D   increase / decrease S (Saturation)");
        let _ = io::stdout().flush();
    }

    fn print_status(&self) {
        let strip = self
            .mapper
            .xy_to_strip(self.x_range.0, self.y_range.0)
            .map(|(ch, led)| format!("ch={ch} led={led}"))
            .unwrap_or_else(|| "unmapped".into());
        println!(
            "[interactive:{}] X={}..{} Y={}..{} ({strip}) | RGB({}, {}, {}) | HSV({}, {}, {})",
            self.color_mode.label(),
            self.x_range.0,
            self.x_range.1,
            self.y_range.0,
            self.y_range.1,
            self.color.r,
            self.color.g,
            self.color.b,
            self.hsv.0,
            self.hsv.1,
            self.hsv.2
        );
        let _ = io::stdout().flush();
    }
}

impl FrameFiller for InteractiveFiller {
    fn name(&self) -> &str {
        "interactive"
    }

    fn fill(&mut self, fb: &mut FrameBuffer, ctx: &FrameContext) {
        while let Ok(line) = self.rx.try_recv() {
            match parse_command(&line) {
                Ok(Some(cmd)) => self.apply_cmd(cmd),
                Ok(None) => {}
                Err(err) => eprintln!("[interactive] {err}"),
            }
        }

        fb.clear(Rgb::BLACK);
        if !self.enabled {
            return;
        }

        let draw_color = self.color.scale(ctx.brightness);
        for y in self.y_range.0..=self.y_range.1 {
            for x in self.x_range.0..=self.x_range.1 {
                fb.set(x, y, draw_color);
            }
        }
    }

    fn handle_event(&mut self, event: FillerEvent) {
        match event {
            FillerEvent::MoveCursor { dx, dy } => {
                let w = self.mapper.width() as isize;
                let h = self.mapper.height() as isize;
                if w == 0 || h == 0 {
                    return;
                }
                let nx = (self.x_range.0 as isize + dx).rem_euclid(w) as usize;
                let ny = (self.y_range.0 as isize + dy).rem_euclid(h) as usize;
                self.x_range = (nx, nx);
                self.y_range = (ny, ny);
                self.enabled = true;
                self.print_status();
            }
            FillerEvent::ToggleColorMode => {
                self.color_mode = match self.color_mode {
                    ColorMode::Rgb => {
                        self.hsv = rgb_to_hsv(self.color);
                        ColorMode::Hsv
                    }
                    ColorMode::Hsv => ColorMode::Rgb,
                };
                self.print_status();
            }
            FillerEvent::ColorKey { key, shift } => self.apply_color_key(key, shift),
            FillerEvent::AdjustHsv {
                sat_delta,
                val_delta,
            } => {
                self.color_mode = ColorMode::Hsv;
                self.hsv.1 = (self.hsv.1 as i16 + sat_delta).clamp(0, 255) as u8;
                self.hsv.2 = (self.hsv.2 as i16 + val_delta).clamp(0, 255) as u8;
                self.color = hsv_to_rgb(self.hsv.0, self.hsv.1, self.hsv.2);
                self.enabled = true;
                self.print_status();
            }
        }
    }

    fn captures_arrows(&self) -> bool {
        true
    }

    fn should_quit(&self) -> bool {
        self.quit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framebuffer::MatrixConfig;

    #[test]
    fn parses_ranges_and_colors() {
        assert_eq!(parse_command("x 10"), Ok(Some(InteractiveCmd::SetXRange(10, 10))));
        assert_eq!(parse_command("x 0..47"), Ok(Some(InteractiveCmd::SetXRange(0, 47))));
        assert_eq!(parse_command("y 3..1"), Ok(Some(InteractiveCmd::SetYRange(1, 3))));
        assert_eq!(
            parse_command("rgb 255 0 12"),
            Ok(Some(InteractiveCmd::SetRgb(Rgb::new(255, 0, 12))))
        );
        assert_eq!(
            parse_command("hsv 85 255 48"),
            Ok(Some(InteractiveCmd::SetHsv(85, 255, 48)))
        );
        assert!(parse_command("rgb 300 0 0").is_err());
        assert_eq!(parse_command("   "), Ok(None));
    }

    #[test]
    fn hue_group_cycles_forward_and_reverse() {
        assert_eq!(cycle_hue_group(0, &RED_HUES, false), 21);
        assert_eq!(cycle_hue_group(21, &RED_HUES, false), 43);
        assert_eq!(cycle_hue_group(43, &RED_HUES, false), 0);
        assert_eq!(cycle_hue_group(0, &RED_HUES, true), 43);
        assert_eq!(cycle_hue_group(86, &GREEN_HUES, false), 128);
        assert_eq!(cycle_hue_group(128, &BLUE_HUES, false), 172);
    }

    #[test]
    fn hsv_mode_preserves_hue_when_value_hits_zero() {
        let cfg = MatrixConfig {
            width: 4,
            height: 2,
            num_channels: 1,
            leds_per_channel: 8,
            ..MatrixConfig::default()
        };
        let mut f = InteractiveFiller::new(MatrixMapper::from_config(&cfg));
        f.handle_event(FillerEvent::ToggleColorMode);
        f.handle_event(FillerEvent::ColorKey {
            key: ColorKey::R,
            shift: false,
        });
        assert_eq!(f.hsv.0, 0);
        f.handle_event(FillerEvent::AdjustHsv {
            sat_delta: 0,
            val_delta: -255,
        });
        assert_eq!(f.hsv, (0, 255, 0));
        assert_eq!(f.color, Rgb::BLACK);
        f.handle_event(FillerEvent::AdjustHsv {
            sat_delta: -32,
            val_delta: 160,
        });
        assert_eq!(f.hsv, (0, 223, 160));
    }
}
