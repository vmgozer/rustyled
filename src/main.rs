//! Entrypoint: loads defaults -> optional TOML config (`--config` or `./rustyled.toml`)
//! -> CLI flags, builds `FrameBuffer` + `PatternSequencer` + selected `FrameRenderer`,
//! and runs the unified frame loop.

use rpi5_quad_spi_leds::config::{AppConfig, DEFAULT_CONFIG_FILE};
use rpi5_quad_spi_leds::filler::{FrameContext, PatternKind};
use rpi5_quad_spi_leds::framebuffer::{
    FrameBuffer, MatrixConfig, MatrixMapper, Origin, Rgb, ScanDirection, WiringOrder,
};
#[cfg(any(feature = "sim", feature = "rpi5-ws28xx"))]
use rpi5_quad_spi_leds::renderer;
use rpi5_quad_spi_leds::renderer::{FrameRenderer, RenderEvent};
use rpi5_quad_spi_leds::sequencer::{
    PatternSequence, PatternSequencer, RepeatCount, SequenceStep, TransitionFill,
};
use std::env;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(feature = "rpi5-ws28xx")]
use rpi5_quad_spi_leds::config::ColorOrder;

#[derive(Debug, Default)]
struct CliOverrides {
    config_path: Option<PathBuf>,
    width: Option<usize>,
    height: Option<usize>,
    num_channels: Option<usize>,
    leds_per_channel: Option<usize>,
    scan: Option<ScanDirection>,
    wiring: Option<WiringOrder>,
    origin: Option<Origin>,
    target_fps: Option<u64>,
    pattern: Option<PatternKind>,
    brightness: Option<u8>,
    duration_secs: Option<f64>,
    repeat: Option<RepeatCount>,
    delay_secs: Option<f64>,
    fill_color: Option<Rgb>,
    fill_duration_secs: Option<f64>,
    loop_mode: Option<RepeatCount>,
    #[cfg(feature = "sim")]
    dot_shape: Option<renderer::sim::DotShape>,
    #[cfg(feature = "sim")]
    gap_h: Option<u32>,
    #[cfg(feature = "sim")]
    gap_v: Option<u32>,
    #[cfg(feature = "sim")]
    cell_size: Option<u32>,
    #[cfg(all(feature = "sim", feature = "rpi5-ws28xx"))]
    use_sim: bool,
    #[cfg(feature = "rpi5-ws28xx")]
    spi_hz: Option<u32>,
    #[cfg(feature = "rpi5-ws28xx")]
    bit_0: Option<u8>,
    #[cfg(feature = "rpi5-ws28xx")]
    bit_1: Option<u8>,
    #[cfg(feature = "rpi5-ws28xx")]
    reset_bytes: Option<usize>,
    #[cfg(feature = "rpi5-ws28xx")]
    color_order: Option<ColorOrder>,
}

struct ResolvedConfig {
    matrix: MatrixConfig,
    pattern: PatternKind,
    #[cfg(any(feature = "sim", feature = "rpi5-ws28xx"))]
    brightness: Option<u8>,
    sequence: PatternSequence,
    #[cfg(feature = "sim")]
    sim: renderer::sim::DisplaySimConfig,
    #[cfg(feature = "rpi5-ws28xx")]
    hardware: renderer::rpi5_ws28xx::Rpi5Ws28xxConfig,
    #[cfg(all(feature = "sim", feature = "rpi5-ws28xx"))]
    use_sim: bool,
    loaded_config: Option<PathBuf>,
}

fn parse_repeat(s: &str) -> Result<RepeatCount, String> {
    match s.to_ascii_lowercase().as_str() {
        "inf" | "infinite" | "forever" => Ok(RepeatCount::Infinite),
        "once" => Ok(RepeatCount::Times(1)),
        _ => {
            let n: usize = s
                .parse()
                .map_err(|_| format!("invalid repeat/loop value '{s}' (expected N | once | inf)"))?;
            if n == 0 {
                return Err("repeat/loop count must be >= 1".into());
            }
            Ok(RepeatCount::Times(n))
        }
    }
}

fn parse_rgb_triplet(s: &str) -> Result<Rgb, String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 3 {
        return Err(format!("invalid RGB color '{s}' (expected r,g,b)"));
    }
    let r: u8 = parts[0].trim().parse().map_err(|_| "r must be 0..=255")?;
    let g: u8 = parts[1].trim().parse().map_err(|_| "g must be 0..=255")?;
    let b: u8 = parts[2].trim().parse().map_err(|_| "b must be 0..=255")?;
    Ok(Rgb::new(r, g, b))
}

#[cfg(feature = "rpi5-ws28xx")]
fn parse_u8_hex_or_dec(s: &str, name: &str) -> Result<u8, String> {
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u8::from_str_radix(hex, 16).map_err(|_| format!("{name} must be 0..=255 (hex or decimal)"))
    } else {
        s.parse::<u8>()
            .map_err(|_| format!("{name} must be 0..=255 (hex or decimal)"))
    }
}

fn print_help() {
    println!(
        "rustyled (rpi5-quad-spi-leds) — Modular LED Matrix Driver & Simulator

Precedence: built-in defaults -> config file (--config or ./{DEFAULT_CONFIG_FILE}) -> CLI flags

USAGE:
  rpi5-quad-spi-leds [OPTIONS]

CONFIG:
  --config <PATH>          TOML config file path (auto-loads ./{DEFAULT_CONFIG_FILE} if present)

GEOMETRY & TIMING:
  --width <N>              Logical display width (default: 144)
  --height <N>             Logical display height (default: 4)
  --channels <N>           Physical output channels, 1..=4 on RPi 5 (default: 4)
  --leds-per-channel <N>   Physical LEDs per channel (default: 144)
  --scan <AXIS>            horizontal | vertical (default: horizontal)
  --wiring <ORDER>         progressive | serpentine (default: progressive)
  --origin <CORNER>        top-left | top-right | bottom-left | bottom-right (default: top-left)
  --fps <N>                Target refresh rate (default: 50)

PATTERN, BRIGHTNESS & SEQUENCER:
  --pattern <NAME>         rainbow | matrix-test | chaser | gradient | solid | interactive
  --brightness <0..=255>   Runtime brightness (default: 48 on rpi5-ws28xx, 220 on sim)
  --duration <SECS>        Step duration (fractional seconds; overrides [[sequence.steps]])
  --repeat <N|once|inf>    Repeat count for the CLI step (default: inf)
  --delay <SECS>           Delay between repeats (fractional seconds, e.g. 0.25)
  --fill-color <R,G,B>     Transition fill color before next step (e.g. 0,0,0)
  --fill-duration <SECS>   Transition fill hold time (default: 0.25)
  --loop <N|once|inf>      Sequence list loop count (default: inf)

SIMULATOR APPEARANCE (feature: sim):
  --dot-shape <SHAPE>      square | rounded (default: rounded)
  --gap-h <PX>             Horizontal gap between dots in px (default: 2)
  --gap-v <PX>             Vertical gap between dots in px (default: 2)
  --cell-size <PX>         Explicit LED cell size in px (auto-fitted if omitted)
  --sim                    Select simulator when both sim and rpi5-ws28xx are compiled

HARDWARE TIMING (feature: rpi5-ws28xx):
  --spi-hz <HZ>            SPI clock rate (default: 6400000)
  --bit-0 <BYTE>           '0' bit waveform byte, dec or 0x.. (default: 0xC0; try 0xE0 for ARZ)
  --bit-1 <BYTE>           '1' bit waveform byte, dec or 0x.. (default: 0xFC)
  --reset-bytes <N>        Trailing 0x00 latch bytes (default: 250)
  --color-order <ORDER>    grb | rgb | brg | bgr | rbg | gbr (default: grb)

  -h, --help               Show this help text"
    );
}

fn next_val<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, String> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_non_neg_secs(s: &str, name: &str) -> Result<f64, String> {
    let val: f64 = s
        .parse()
        .map_err(|_| format!("{name} must be a non-negative number"))?;
    if val < 0.0 || !val.is_finite() {
        return Err(format!("{name} must be a finite non-negative number"));
    }
    Ok(val)
}

fn parse_args() -> Result<Option<CliOverrides>, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut cli = CliOverrides::default();
    let mut i = 0;

    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "-h" | "--help" => {
                print_help();
                return Ok(None);
            }
            "--config" => cli.config_path = Some(PathBuf::from(next_val(&args, &mut i, flag)?)),
            "--width" => {
                cli.width = Some(
                    next_val(&args, &mut i, flag)?
                        .parse()
                        .map_err(|_| "width must be a positive integer")?,
                );
            }
            "--height" => {
                cli.height = Some(
                    next_val(&args, &mut i, flag)?
                        .parse()
                        .map_err(|_| "height must be a positive integer")?,
                );
            }
            "--channels" => {
                cli.num_channels = Some(
                    next_val(&args, &mut i, flag)?
                        .parse()
                        .map_err(|_| "channels must be a positive integer")?,
                );
            }
            "--leds-per-channel" => {
                cli.leds_per_channel = Some(
                    next_val(&args, &mut i, flag)?
                        .parse()
                        .map_err(|_| "leds-per-channel must be a positive integer")?,
                );
            }
            "--scan" => cli.scan = Some(ScanDirection::parse(next_val(&args, &mut i, flag)?)?),
            "--wiring" => cli.wiring = Some(WiringOrder::parse(next_val(&args, &mut i, flag)?)?),
            "--origin" => cli.origin = Some(Origin::parse(next_val(&args, &mut i, flag)?)?),
            "--fps" => {
                cli.target_fps = Some(
                    next_val(&args, &mut i, flag)?
                        .parse()
                        .map_err(|_| "fps must be a positive integer")?,
                );
            }
            "--pattern" => cli.pattern = Some(PatternKind::parse(next_val(&args, &mut i, flag)?)?),
            "--brightness" => {
                cli.brightness = Some(
                    next_val(&args, &mut i, flag)?
                        .parse()
                        .map_err(|_| "brightness must be 0..=255")?,
                );
            }
            "--duration" => {
                cli.duration_secs = Some(parse_non_neg_secs(
                    next_val(&args, &mut i, flag)?,
                    "duration",
                )?);
            }
            "--repeat" => cli.repeat = Some(parse_repeat(next_val(&args, &mut i, flag)?)?),
            "--delay" => {
                cli.delay_secs = Some(parse_non_neg_secs(next_val(&args, &mut i, flag)?, "delay")?);
            }
            "--fill-color" => {
                cli.fill_color = Some(parse_rgb_triplet(next_val(&args, &mut i, flag)?)?);
            }
            "--fill-duration" => {
                cli.fill_duration_secs = Some(parse_non_neg_secs(
                    next_val(&args, &mut i, flag)?,
                    "fill-duration",
                )?);
            }
            "--loop" => cli.loop_mode = Some(parse_repeat(next_val(&args, &mut i, flag)?)?),
            "--dot-shape" => {
                let val = next_val(&args, &mut i, flag)?;
                #[cfg(feature = "sim")]
                {
                    cli.dot_shape = Some(renderer::sim::DotShape::parse(val)?);
                }
                #[cfg(not(feature = "sim"))]
                {
                    let _ = val;
                    eprintln!("warning: --dot-shape ignored (sim feature not enabled)");
                }
            }
            "--gap-h" => {
                let val: u32 = next_val(&args, &mut i, flag)?
                    .parse()
                    .map_err(|_| "gap-h must be a non-negative integer")?;
                #[cfg(feature = "sim")]
                {
                    cli.gap_h = Some(val);
                }
                #[cfg(not(feature = "sim"))]
                {
                    let _ = val;
                }
            }
            "--gap-v" => {
                let val: u32 = next_val(&args, &mut i, flag)?
                    .parse()
                    .map_err(|_| "gap-v must be a non-negative integer")?;
                #[cfg(feature = "sim")]
                {
                    cli.gap_v = Some(val);
                }
                #[cfg(not(feature = "sim"))]
                {
                    let _ = val;
                }
            }
            "--cell-size" => {
                let val: u32 = next_val(&args, &mut i, flag)?
                    .parse()
                    .map_err(|_| "cell-size must be a positive integer")?;
                #[cfg(feature = "sim")]
                {
                    cli.cell_size = Some(val.max(1));
                }
                #[cfg(not(feature = "sim"))]
                {
                    let _ = val;
                }
            }
            "--spi-hz" => {
                let val: u32 = next_val(&args, &mut i, flag)?
                    .parse()
                    .map_err(|_| "spi-hz must be a positive integer")?;
                #[cfg(feature = "rpi5-ws28xx")]
                {
                    cli.spi_hz = Some(val);
                }
                #[cfg(not(feature = "rpi5-ws28xx"))]
                {
                    let _ = val;
                }
            }
            "--bit-0" => {
                let val = next_val(&args, &mut i, flag)?;
                #[cfg(feature = "rpi5-ws28xx")]
                {
                    cli.bit_0 = Some(parse_u8_hex_or_dec(val, "bit-0")?);
                }
                #[cfg(not(feature = "rpi5-ws28xx"))]
                {
                    let _ = val;
                }
            }
            "--bit-1" => {
                let val = next_val(&args, &mut i, flag)?;
                #[cfg(feature = "rpi5-ws28xx")]
                {
                    cli.bit_1 = Some(parse_u8_hex_or_dec(val, "bit-1")?);
                }
                #[cfg(not(feature = "rpi5-ws28xx"))]
                {
                    let _ = val;
                }
            }
            "--reset-bytes" => {
                let val: usize = next_val(&args, &mut i, flag)?
                    .parse()
                    .map_err(|_| "reset-bytes must be a non-negative integer")?;
                #[cfg(feature = "rpi5-ws28xx")]
                {
                    cli.reset_bytes = Some(val);
                }
                #[cfg(not(feature = "rpi5-ws28xx"))]
                {
                    let _ = val;
                }
            }
            "--color-order" => {
                let val = next_val(&args, &mut i, flag)?;
                #[cfg(feature = "rpi5-ws28xx")]
                {
                    cli.color_order = Some(ColorOrder::parse(val)?);
                }
                #[cfg(not(feature = "rpi5-ws28xx"))]
                {
                    let _ = val;
                }
            }
            "--sim" => {
                #[cfg(all(feature = "sim", feature = "rpi5-ws28xx"))]
                {
                    cli.use_sim = true;
                }
                #[cfg(not(feature = "sim"))]
                {
                    return Err("this binary was built without the 'sim' feature".into());
                }
            }
            other => return Err(format!("unknown argument '{other}' (try --help)")),
        }
        i += 1;
    }

    Ok(Some(cli))
}

fn resolve_config(cli: CliOverrides) -> Result<ResolvedConfig, String> {
    // 1. Load optional TOML file (explicit --config errors if missing; default auto-loads if present)
    let (file_cfg, loaded_config) = if let Some(ref path) = cli.config_path {
        (AppConfig::load_file(path)?, Some(path.clone()))
    } else {
        let default_path = Path::new(DEFAULT_CONFIG_FILE);
        if default_path.exists() {
            (
                AppConfig::load_file(default_path)?,
                Some(default_path.to_path_buf()),
            )
        } else {
            (AppConfig::default(), None)
        }
    };

    // 2. Built-in defaults -> file config -> CLI overrides for [matrix]
    let mut matrix = MatrixConfig::default();
    file_cfg.apply_matrix(&mut matrix)?;
    if let Some(v) = cli.width {
        matrix.width = v;
    }
    if let Some(v) = cli.height {
        matrix.height = v;
    }
    if let Some(v) = cli.num_channels {
        matrix.num_channels = v;
    }
    if let Some(v) = cli.leds_per_channel {
        matrix.leds_per_channel = v;
    }
    if let Some(v) = cli.scan {
        matrix.scan = v;
    }
    if let Some(v) = cli.wiring {
        matrix.wiring = v;
    }
    if let Some(v) = cli.origin {
        matrix.origin = v;
    }
    if let Some(v) = cli.target_fps {
        matrix.target_fps = v;
    }

    // 3. Pattern & brightness
    let file_pattern = match file_cfg.runtime.pattern {
        Some(ref s) => Some(PatternKind::parse(s)?),
        None => None,
    };
    let pattern = cli.pattern.or(file_pattern).unwrap_or(PatternKind::Rainbow);
    #[cfg(any(feature = "sim", feature = "rpi5-ws28xx"))]
    let brightness = cli.brightness.or(file_cfg.runtime.brightness);

    // 4. Sequence (CLI single-step flags override file sequence when explicitly given)
    let cli_has_step = cli.pattern.is_some()
        || cli.duration_secs.is_some()
        || cli.repeat.is_some()
        || cli.delay_secs.is_some()
        || cli.fill_color.is_some()
        || cli.fill_duration_secs.is_some();

    let sequence = if cli_has_step {
        let transition_fill = cli.fill_color.map(|c| {
            TransitionFill::color(c, Duration::from_secs_f64(cli.fill_duration_secs.unwrap_or(0.25)))
        });
        let step = if let Some(secs) = cli.duration_secs {
            SequenceStep {
                pattern,
                duration: Duration::from_secs_f64(secs),
                repeat: cli.repeat.unwrap_or(RepeatCount::Infinite),
                delay: Duration::from_secs_f64(cli.delay_secs.unwrap_or(0.0)),
                transition_fill,
            }
        } else {
            SequenceStep::infinite(pattern)
        };
        PatternSequence {
            steps: vec![step],
            loop_mode: cli.loop_mode.unwrap_or(RepeatCount::Infinite),
        }
    } else if let Some(mut file_seq) = file_cfg.build_sequence()? {
        if let Some(lm) = cli.loop_mode {
            file_seq.loop_mode = lm;
        }
        file_seq
    } else {
        PatternSequence::single_infinite(pattern)
    };

    // 5. Simulator appearance
    #[cfg(feature = "sim")]
    let sim = {
        let mut s = renderer::sim::DisplaySimConfig::default();
        if let Some(ref shape) = file_cfg.sim.dot_shape {
            s.dot_shape = renderer::sim::DotShape::parse(shape)?;
        }
        if let Some(v) = file_cfg.sim.gap_h {
            s.gap_h = v;
        }
        if let Some(v) = file_cfg.sim.gap_v {
            s.gap_v = v;
        }
        if let Some(v) = file_cfg.sim.cell_size {
            s.cell_size = Some(v.max(1));
        }
        if let Some(v) = cli.dot_shape {
            s.dot_shape = v;
        }
        if let Some(v) = cli.gap_h {
            s.gap_h = v;
        }
        if let Some(v) = cli.gap_v {
            s.gap_v = v;
        }
        if let Some(v) = cli.cell_size {
            s.cell_size = Some(v);
        }
        s
    };

    // 6. Hardware timing
    #[cfg(feature = "rpi5-ws28xx")]
    let hardware = {
        let mut hw = renderer::rpi5_ws28xx::Rpi5Ws28xxConfig::default();
        if let Some(devs) = file_cfg.hardware.spi_devices {
            hw.spi_devices = devs;
        }
        if let Some(v) = file_cfg.hardware.spi_hz {
            hw.spi_hz = v;
        }
        if let Some(v) = file_cfg.hardware.bit_0 {
            hw.bit_0 = v;
        }
        if let Some(v) = file_cfg.hardware.bit_1 {
            hw.bit_1 = v;
        }
        if let Some(v) = file_cfg.hardware.reset_bytes {
            hw.reset_bytes = v;
        }
        if let Some(ref co) = file_cfg.hardware.color_order {
            hw.color_order = ColorOrder::parse(co)?;
        }
        if let Some(v) = cli.spi_hz {
            hw.spi_hz = v;
        }
        if let Some(v) = cli.bit_0 {
            hw.bit_0 = v;
        }
        if let Some(v) = cli.bit_1 {
            hw.bit_1 = v;
        }
        if let Some(v) = cli.reset_bytes {
            hw.reset_bytes = v;
        }
        if let Some(v) = cli.color_order {
            hw.color_order = v;
        }
        hw
    };

    Ok(ResolvedConfig {
        matrix,
        pattern,
        #[cfg(any(feature = "sim", feature = "rpi5-ws28xx"))]
        brightness,
        sequence,
        #[cfg(feature = "sim")]
        sim,
        #[cfg(feature = "rpi5-ws28xx")]
        hardware,
        #[cfg(all(feature = "sim", feature = "rpi5-ws28xx"))]
        use_sim: cli.use_sim,
        loaded_config,
    })
}

fn build_renderer(cfg: &ResolvedConfig) -> io::Result<(Box<dyn FrameRenderer>, u8)> {
    #[cfg(all(feature = "sim", feature = "rpi5-ws28xx"))]
    {
        if cfg.use_sim {
            let r = renderer::sim::DisplaySimRenderer::new(&cfg.matrix, cfg.sim.clone())?;
            let b = cfg.brightness.unwrap_or(renderer::sim::DEFAULT_BRIGHTNESS);
            return Ok((Box::new(r), b));
        }
        let r = renderer::rpi5_ws28xx::Rpi5Ws28xxRenderer::new(&cfg.matrix, &cfg.hardware)?;
        let b = cfg
            .brightness
            .unwrap_or(renderer::rpi5_ws28xx::DEFAULT_BRIGHTNESS);
        return Ok((Box::new(r), b));
    }

    #[cfg(all(feature = "sim", not(feature = "rpi5-ws28xx")))]
    {
        let r = renderer::sim::DisplaySimRenderer::new(&cfg.matrix, cfg.sim.clone())?;
        let b = cfg.brightness.unwrap_or(renderer::sim::DEFAULT_BRIGHTNESS);
        Ok((Box::new(r), b))
    }

    #[cfg(all(feature = "rpi5-ws28xx", not(feature = "sim")))]
    {
        let r = renderer::rpi5_ws28xx::Rpi5Ws28xxRenderer::new(&cfg.matrix, &cfg.hardware)?;
        let b = cfg
            .brightness
            .unwrap_or(renderer::rpi5_ws28xx::DEFAULT_BRIGHTNESS);
        Ok((Box::new(r), b))
    }

    #[cfg(not(any(feature = "sim", feature = "rpi5-ws28xx")))]
    {
        let _ = cfg;
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no renderer feature enabled; build with --features sim or --features rpi5-ws28xx",
        ))
    }
}

fn main() -> io::Result<()> {
    let Some(cli) = parse_args().map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))?
    else {
        return Ok(());
    };

    let cfg = resolve_config(cli).map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))?;

    let require_physical = cfg!(feature = "rpi5-ws28xx")
        && !(cfg!(feature = "sim") && {
            #[cfg(all(feature = "sim", feature = "rpi5-ws28xx"))]
            {
                cfg.use_sim
            }
            #[cfg(not(all(feature = "sim", feature = "rpi5-ws28xx")))]
            {
                false
            }
        });

    cfg.matrix
        .validate(require_physical)
        .map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))?;

    let (mut renderer, mut brightness) = build_renderer(&cfg)?;
    let mapper = MatrixMapper::from_config(&cfg.matrix);
    let mut sequencer = PatternSequencer::new(cfg.sequence, mapper);
    let mut fb = FrameBuffer::new(cfg.matrix.width, cfg.matrix.height);

    if let Some(ref path) = cfg.loaded_config {
        println!("Loaded config: {}", path.display());
    }

    let frame_budget = Duration::from_micros(1_000_000 / cfg.matrix.target_fps);
    let run_start = Instant::now();
    let mut last_frame = run_start;
    let mut frame_index: u32 = 0;

    println!(
        "Running {}x{} ({} px, {}, {}, {}) on {} | start={} brightness={}/255 @ {} Hz",
        cfg.matrix.width,
        cfg.matrix.height,
        cfg.matrix.logical_pixels(),
        cfg.matrix.scan,
        cfg.matrix.wiring,
        cfg.matrix.origin,
        renderer.name(),
        cfg.pattern,
        brightness,
        cfg.matrix.target_fps
    );

    loop {
        let frame_start = Instant::now();
        let dt = frame_start.duration_since(last_frame);
        last_frame = frame_start;

        let ctx = FrameContext {
            frame_index,
            elapsed: frame_start.duration_since(run_start),
            dt,
            brightness,
        };

        sequencer.fill(&mut fb, &ctx);
        let outcome = renderer.render(
            &fb,
            brightness,
            sequencer.active_name(),
            sequencer.captures_arrows(),
        )?;

        let mut should_exit = sequencer.is_finished() || sequencer.should_quit();
        for ev in outcome.events {
            match ev {
                RenderEvent::Exit => should_exit = true,
                RenderEvent::AdjustBrightness(delta) => {
                    brightness = (brightness as i16 + delta).clamp(0, 255) as u8;
                    println!("brightness={brightness}/255");
                }
                RenderEvent::CyclePattern(delta) => {
                    let next = sequencer.active_pattern().step_cycle(delta);
                    sequencer.switch_pattern(next);
                    println!("pattern={next}");
                }
                RenderEvent::Filler(fe) => sequencer.handle_event(fe),
            }
        }

        if should_exit {
            break;
        }

        frame_index = frame_index.wrapping_add(1);

        let elapsed = frame_start.elapsed();
        if elapsed < frame_budget {
            thread::sleep(frame_budget - elapsed);
        }
    }

    Ok(())
}
