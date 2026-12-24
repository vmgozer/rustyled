//! Desktop graphical LED matrix simulator (`winit` + `softbuffer`).
//!
//! Uses runtime `dlopen` on Linux (X11/Wayland) so no `-dev` system headers are needed.
//! Renders the exact same `FrameBuffer` as the physical RPi 5 backend with configurable
//! dot shape (`square` / `rounded`), independent H/V gaps, and live runtime controls.

use super::{FrameRenderer, RenderEvent, RenderOutcome};
use crate::filler::{ColorKey, FillerEvent};
use crate::framebuffer::{FrameBuffer, MatrixConfig};
use softbuffer::{Context, Surface};
use std::io;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::window::{Window, WindowAttributes, WindowId};

/// Vivid default brightness (~86%) for desktop monitor simulation.
pub const DEFAULT_BRIGHTNESS: u8 = 220;

const BRIGHTNESS_STEP: i16 = 8;
const HSV_STEP: i16 = 16;
const BG_COLOR: u32 = 0x0010_1216; // matte dark panel background
const OUTER_PAD: u32 = 12;

/// Visual shape of each simulated LED pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DotShape {
    Square,
    Rounded,
}

impl DotShape {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "square" | "sq" | "rect" => Ok(Self::Square),
            "rounded" | "round" | "circle" | "dot" => Ok(Self::Rounded),
            other => Err(format!(
                "invalid dot shape '{other}' (expected: square | rounded)"
            )),
        }
    }
}

/// Appearance settings for the graphical LED simulator.
#[derive(Clone, Debug)]
pub struct DisplaySimConfig {
    pub dot_shape: DotShape,
    pub gap_h: u32,
    pub gap_v: u32,
    /// Optional explicit LED cell size in pixels (auto-fitted if `None`).
    pub cell_size: Option<u32>,
}

impl Default for DisplaySimConfig {
    fn default() -> Self {
        Self {
            dot_shape: DotShape::Rounded,
            gap_h: 2,
            gap_v: 2,
            cell_size: None,
        }
    }
}

struct SimApp {
    window_size: (u32, u32),
    window: Option<Rc<Window>>,
    surface: Option<Surface<Rc<Window>, Rc<Window>>>,
    events: Vec<RenderEvent>,
    arrows_for_filler: bool,
    modifiers: ModifiersState,
    initial_title: String,
}

impl SimApp {
    fn ensure_window(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = WindowAttributes::default()
            .with_title(self.initial_title.clone())
            .with_inner_size(LogicalSize::new(self.window_size.0, self.window_size.1))
            .with_resizable(true);
        match event_loop.create_window(attrs) {
            Ok(win) => {
                let win = Rc::new(win);
                let surface = Context::new(Rc::clone(&win))
                    .ok()
                    .and_then(|ctx| Surface::new(&ctx, Rc::clone(&win)).ok());
                self.window = Some(win);
                self.surface = surface;
            }
            Err(e) => {
                eprintln!("simulator window creation error: {e}");
                self.events.push(RenderEvent::Exit);
            }
        }
    }
}

impl ApplicationHandler for SimApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.ensure_window(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.events.push(RenderEvent::Exit);
                event_loop.exit();
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        state: ElementState::Pressed,
                        logical_key,
                        ..
                    },
                ..
            } => {
                let shift = self.modifiers.shift_key();
                match logical_key {
                    Key::Named(NamedKey::Escape) => {
                        self.events.push(RenderEvent::Exit);
                        event_loop.exit();
                    }
                    Key::Named(NamedKey::ArrowUp) => {
                        if self.arrows_for_filler {
                            if shift {
                                self.events.push(RenderEvent::Filler(FillerEvent::AdjustHsv {
                                    sat_delta: HSV_STEP,
                                    val_delta: 0,
                                }));
                            } else {
                                self.events
                                    .push(RenderEvent::Filler(FillerEvent::MoveCursor {
                                        dx: 0,
                                        dy: -1,
                                    }));
                            }
                        } else {
                            self.events
                                .push(RenderEvent::AdjustBrightness(BRIGHTNESS_STEP));
                        }
                    }
                    Key::Named(NamedKey::ArrowDown) => {
                        if self.arrows_for_filler {
                            if shift {
                                self.events.push(RenderEvent::Filler(FillerEvent::AdjustHsv {
                                    sat_delta: -HSV_STEP,
                                    val_delta: 0,
                                }));
                            } else {
                                self.events
                                    .push(RenderEvent::Filler(FillerEvent::MoveCursor {
                                        dx: 0,
                                        dy: 1,
                                    }));
                            }
                        } else {
                            self.events
                                .push(RenderEvent::AdjustBrightness(-BRIGHTNESS_STEP));
                        }
                    }
                    Key::Named(NamedKey::ArrowRight) => {
                        if self.arrows_for_filler {
                            if shift {
                                self.events.push(RenderEvent::Filler(FillerEvent::AdjustHsv {
                                    sat_delta: 0,
                                    val_delta: HSV_STEP,
                                }));
                            } else {
                                self.events
                                    .push(RenderEvent::Filler(FillerEvent::MoveCursor {
                                        dx: 1,
                                        dy: 0,
                                    }));
                            }
                        } else {
                            self.events.push(RenderEvent::CyclePattern(1));
                        }
                    }
                    Key::Named(NamedKey::ArrowLeft) => {
                        if self.arrows_for_filler {
                            if shift {
                                self.events.push(RenderEvent::Filler(FillerEvent::AdjustHsv {
                                    sat_delta: 0,
                                    val_delta: -HSV_STEP,
                                }));
                            } else {
                                self.events
                                    .push(RenderEvent::Filler(FillerEvent::MoveCursor {
                                        dx: -1,
                                        dy: 0,
                                    }));
                            }
                        } else {
                            self.events.push(RenderEvent::CyclePattern(-1));
                        }
                    }
                    Key::Character(ref ch) => match ch.as_str() {
                        "+" | "=" => self
                            .events
                            .push(RenderEvent::AdjustBrightness(BRIGHTNESS_STEP)),
                        "-" | "_" => self
                            .events
                            .push(RenderEvent::AdjustBrightness(-BRIGHTNESS_STEP)),
                        "n" | "N" => self.events.push(RenderEvent::CyclePattern(1)),
                        "p" | "P" => self.events.push(RenderEvent::CyclePattern(-1)),
                        "m" | "M" if self.arrows_for_filler => {
                            self.events
                                .push(RenderEvent::Filler(FillerEvent::ToggleColorMode));
                        }
                        "r" if self.arrows_for_filler => {
                            self.events.push(RenderEvent::Filler(FillerEvent::ColorKey {
                                key: ColorKey::R,
                                shift: false,
                            }));
                        }
                        "R" if self.arrows_for_filler => {
                            self.events.push(RenderEvent::Filler(FillerEvent::ColorKey {
                                key: ColorKey::R,
                                shift: true,
                            }));
                        }
                        "g" if self.arrows_for_filler => {
                            self.events.push(RenderEvent::Filler(FillerEvent::ColorKey {
                                key: ColorKey::G,
                                shift: false,
                            }));
                        }
                        "G" if self.arrows_for_filler => {
                            self.events.push(RenderEvent::Filler(FillerEvent::ColorKey {
                                key: ColorKey::G,
                                shift: true,
                            }));
                        }
                        "b" if self.arrows_for_filler => {
                            self.events.push(RenderEvent::Filler(FillerEvent::ColorKey {
                                key: ColorKey::B,
                                shift: false,
                            }));
                        }
                        "B" if self.arrows_for_filler => {
                            self.events.push(RenderEvent::Filler(FillerEvent::ColorKey {
                                key: ColorKey::B,
                                shift: true,
                            }));
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Desktop software-rendered LED matrix simulator.
pub struct DisplaySimRenderer {
    event_loop: EventLoop<()>,
    app: SimApp,
    sim_cfg: DisplaySimConfig,
    fps_window_start: Instant,
    fps_frames: u32,
    measured_fps: f32,
}

impl DisplaySimRenderer {
    pub fn new(matrix: &MatrixConfig, sim_cfg: DisplaySimConfig) -> io::Result<Self> {
        let mut event_loop = EventLoop::new()
            .map_err(|e| io::Error::other(format!("failed to create event loop: {e}")))?;
        event_loop.set_control_flow(ControlFlow::Poll);

        let cell = sim_cfg
            .cell_size
            .unwrap_or_else(|| auto_cell_size(matrix.width, matrix.height, sim_cfg.gap_h, sim_cfg.gap_v));
        let win_w = (matrix.width as u32 * (cell + sim_cfg.gap_h))
            .saturating_sub(sim_cfg.gap_h)
            + OUTER_PAD * 2;
        let win_h = (matrix.height as u32 * (cell + sim_cfg.gap_v))
            .saturating_sub(sim_cfg.gap_v)
            + OUTER_PAD * 2;

        let initial_title = format!(
            "rustyled sim — {}x{} | initializing...",
            matrix.width, matrix.height
        );

        let mut app = SimApp {
            window_size: (win_w.max(320), win_h.max(96)),
            window: None,
            surface: None,
            events: Vec::new(),
            arrows_for_filler: false,
            modifiers: ModifiersState::empty(),
            initial_title,
        };

        // Prime window creation on startup
        let _ = event_loop.pump_app_events(Some(Duration::ZERO), &mut app);

        Ok(Self {
            event_loop,
            app,
            sim_cfg,
            fps_window_start: Instant::now(),
            fps_frames: 0,
            measured_fps: 0.0,
        })
    }

    fn blit(&mut self, fb: &FrameBuffer) -> io::Result<()> {
        let (Some(win), Some(surface)) = (&self.app.window, &mut self.app.surface) else {
            return Ok(());
        };

        let size = win.inner_size();
        let (Some(buf_w), Some(buf_h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };

        surface
            .resize(buf_w, buf_h)
            .map_err(|e| io::Error::other(format!("softbuffer resize failed: {e}")))?;

        let mut buffer = surface
            .buffer_mut()
            .map_err(|e| io::Error::other(format!("softbuffer buffer_mut failed: {e}")))?;

        let sw = buf_w.get() as usize;
        let sh = buf_h.get() as usize;
        buffer.fill(BG_COLOR);

        let mw = fb.width();
        let mh = fb.height();
        if mw == 0 || mh == 0 {
            return buffer
                .present()
                .map_err(|e| io::Error::other(format!("softbuffer present failed: {e}")));
        }

        let gap_h = self.sim_cfg.gap_h as usize;
        let gap_v = self.sim_cfg.gap_v as usize;
        let avail_w = sw.saturating_sub((OUTER_PAD as usize) * 2);
        let avail_h = sh.saturating_sub((OUTER_PAD as usize) * 2);

        let cell_w = ((avail_w + gap_h) / mw).saturating_sub(gap_h).max(1);
        let cell_h = ((avail_h + gap_v) / mh).saturating_sub(gap_v).max(1);
        let cell = self
            .sim_cfg
            .cell_size
            .map(|c| c as usize)
            .unwrap_or_else(|| cell_w.min(cell_h))
            .max(1);

        let pitch_x = cell + gap_h;
        let pitch_y = cell + gap_v;
        let grid_w = (mw * pitch_x).saturating_sub(gap_h);
        let grid_h = (mh * pitch_y).saturating_sub(gap_v);
        let origin_x = (sw.saturating_sub(grid_w)) / 2;
        let origin_y = (sh.saturating_sub(grid_h)) / 2;

        let rounded = self.sim_cfg.dot_shape == DotShape::Rounded && cell >= 4;
        let center = (cell as f32 - 1.0) * 0.5;
        let radius_sq = (cell as f32 * 0.5) * (cell as f32 * 0.5);

        for (my, row) in fb.iter_rows().enumerate() {
            let py0 = origin_y + my * pitch_y;
            for (mx, rgb) in row.iter().enumerate() {
                let px0 = origin_x + mx * pitch_x;
                let packed = ((rgb.r as u32) << 16) | ((rgb.g as u32) << 8) | (rgb.b as u32);
                for dy in 0..cell {
                    let y = py0 + dy;
                    if y >= sh {
                        break;
                    }
                    let dyf = dy as f32 - center;
                    let row_off = y * sw;
                    for dx in 0..cell {
                        let x = px0 + dx;
                        if x >= sw {
                            break;
                        }
                        if rounded {
                            let dxf = dx as f32 - center;
                            if dxf * dxf + dyf * dyf > radius_sq {
                                continue;
                            }
                        }
                        buffer[row_off + x] = packed;
                    }
                }
            }
        }

        buffer
            .present()
            .map_err(|e| io::Error::other(format!("softbuffer present failed: {e}")))
    }
}

impl FrameRenderer for DisplaySimRenderer {
    fn name(&self) -> &str {
        "sim"
    }

    fn render(
        &mut self,
        fb: &FrameBuffer,
        brightness: u8,
        pattern_name: &str,
        arrows_for_filler: bool,
    ) -> io::Result<RenderOutcome> {
        self.app.arrows_for_filler = arrows_for_filler;
        self.app.events.clear();

        let status = self
            .event_loop
            .pump_app_events(Some(Duration::ZERO), &mut self.app);
        if matches!(status, PumpStatus::Exit(_)) {
            return Ok(RenderOutcome {
                events: vec![RenderEvent::Exit],
            });
        }

        self.blit(fb)?;

        self.fps_frames += 1;
        let elapsed = self.fps_window_start.elapsed();
        if elapsed >= Duration::from_millis(500) {
            self.measured_fps = self.fps_frames as f32 / elapsed.as_secs_f32();
            self.fps_frames = 0;
            self.fps_window_start = Instant::now();
            if let Some(win) = &self.app.window {
                let keys = if arrows_for_filler {
                    "arrows=cursor | m=RGB/HSV | r/g/b | Shift+arrows=S/V | +/-=bright | N/P=pattern"
                } else {
                    "+/- or Up/Down=bright | N/P or Left/Right=pattern | Esc=quit"
                };
                win.set_title(&format!(
                    "rustyled sim — {}x{} | {pattern_name} | B={brightness}/255 | {:.1} FPS | {keys}",
                    fb.width(),
                    fb.height(),
                    self.measured_fps
                ));
            }
        }

        Ok(RenderOutcome {
            events: std::mem::take(&mut self.app.events),
        })
    }
}

fn auto_cell_size(width: usize, height: usize, gap_h: u32, gap_v: u32) -> u32 {
    let target_w = 1160.0_f32;
    let target_h = 680.0_f32;
    let cw = (target_w / width.max(1) as f32) - gap_h as f32;
    let ch = (target_h / height.max(1) as f32) - gap_v as f32;
    cw.min(ch).clamp(4.0, 48.0).floor() as u32
}
