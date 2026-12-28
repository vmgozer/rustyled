//! External TOML configuration loader (`rustyled.toml`).
//!
//! Serialization lives exclusively in this module so core modules (`framebuffer`,
//! `filler`, `sequencer`, `renderer`) stay format-agnostic. Swapping TOML for
//! JSON or YAML later only requires changing this file.

use crate::filler::PatternKind;
use crate::framebuffer::{
    MatrixConfig, Origin, Rgb, ScanDirection, StripDirection, StripSpec, WiringOrder,
};
use crate::sequencer::{PatternSequence, RepeatCount, SequenceStep, TransitionFill};
use serde::Deserialize;
use std::fmt;
use std::fs;
use std::path::Path;
use std::time::Duration;

/// Default filename auto-loaded from the current working directory if present.
pub const DEFAULT_CONFIG_FILE: &str = "rustyled.toml";

/// Physical LED wire byte order supported by WS2811 / WS2812B strips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorOrder {
    /// Standard WS2812B / WS2811 GRB order.
    #[default]
    Grb,
    Rgb,
    Brg,
    Bgr,
    Rbg,
    Gbr,
}

impl ColorOrder {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "grb" => Ok(Self::Grb),
            "rgb" => Ok(Self::Rgb),
            "brg" => Ok(Self::Brg),
            "bgr" => Ok(Self::Bgr),
            "rbg" => Ok(Self::Rbg),
            "gbr" => Ok(Self::Gbr),
            other => Err(format!(
                "invalid color_order '{other}' (expected: grb | rgb | brg | bgr | rbg | gbr)"
            )),
        }
    }

    #[inline]
    pub fn reorder(self, rgb: Rgb) -> [u8; 3] {
        match self {
            Self::Grb => [rgb.g, rgb.r, rgb.b],
            Self::Rgb => [rgb.r, rgb.g, rgb.b],
            Self::Brg => [rgb.b, rgb.r, rgb.g],
            Self::Bgr => [rgb.b, rgb.g, rgb.r],
            Self::Rbg => [rgb.r, rgb.b, rgb.g],
            Self::Gbr => [rgb.g, rgb.b, rgb.r],
        }
    }
}

impl fmt::Display for ColorOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Grb => f.write_str("grb"),
            Self::Rgb => f.write_str("rgb"),
            Self::Brg => f.write_str("brg"),
            Self::Bgr => f.write_str("bgr"),
            Self::Rbg => f.write_str("rbg"),
            Self::Gbr => f.write_str("gbr"),
        }
    }
}

/// Top-level TOML file schema. All sections and fields are optional.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    #[serde(default)]
    pub matrix: MatrixFileConfig,
    #[serde(default)]
    pub runtime: RuntimeFileConfig,
    #[serde(default)]
    pub sim: SimFileConfig,
    #[serde(default)]
    pub hardware: HardwareFileConfig,
    #[serde(default)]
    pub sequence: Option<SequenceFileConfig>,
    #[serde(default)]
    pub server: ServerFileConfig,
    #[serde(default)]
    pub observability: ObservabilityFileConfig,
    #[serde(default)]
    pub client: ClientFileConfig,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatrixFileConfig {
    pub width: Option<usize>,
    pub height: Option<usize>,
    pub num_channels: Option<usize>,
    pub leds_per_channel: Option<usize>,
    pub scan: Option<String>,
    pub wiring: Option<String>,
    pub origin: Option<String>,
    pub target_fps: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeFileConfig {
    pub pattern: Option<String>,
    pub brightness: Option<u8>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimFileConfig {
    pub dot_shape: Option<String>,
    pub gap_h: Option<u32>,
    pub gap_v: Option<u32>,
    pub cell_size: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareFileConfig {
    pub spi_devices: Option<Vec<String>>,
    pub spi_hz: Option<u32>,
    pub bit_0: Option<u8>,
    pub bit_1: Option<u8>,
    pub reset_bytes: Option<usize>,
    pub color_order: Option<String>,
    #[serde(default)]
    pub strips: Vec<StripFileConfig>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StripFileConfig {
    pub output: String,
    pub leds: usize,
    pub direction: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerFeaturesFileConfig {
    pub prometheus_metrics: Option<bool>,
    pub sse_telemetry: Option<bool>,
    pub playback: Option<bool>,
    pub raw_clips: Option<bool>,
    pub maintenance_mode: Option<bool>,
    pub self_test: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerFileConfig {
    pub controller_name: Option<String>,
    pub http_bind: Option<String>,
    pub control_security: Option<String>,
    pub api_token: Option<String>,
    pub ddp_bind: Option<String>,
    pub ddp_security: Option<String>,
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
    pub client_ca: Option<String>,
    pub start_in_maintenance: Option<bool>,
    pub max_brightness: Option<u8>,
    pub buffer_depth: Option<usize>,
    pub loss_policy: Option<String>,
    pub max_sse_clients: Option<usize>,
    pub max_playlist_bytes: Option<usize>,
    pub idle_timeout_secs: Option<f64>,
    pub idle_action: Option<String>,
    pub idle_hold_secs: Option<f64>,
    pub lease_ttl_secs: Option<f64>,
    pub stream_stall_timeout_secs: Option<f64>,
    #[serde(default)]
    pub features: ServerFeaturesFileConfig,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservabilityFileConfig {
    pub prometheus_enabled: Option<bool>,
    pub metrics_bind: Option<String>,
    pub log_level: Option<String>,
    pub log_format: Option<String>,
    pub log_file: Option<String>,
    pub otlp_enabled: Option<bool>,
    pub otlp_endpoint: Option<String>,
    pub otlp_interval_secs: Option<u64>,
    pub service_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientFileConfig {
    pub control_security: Option<String>,
    pub ddp_security: Option<String>,
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
    pub server_ca: Option<String>,
    pub allow_insecure: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SequenceFileConfig {
    pub loop_mode: Option<RepeatValue>,
    /// Default playback duration (fractional seconds) for steps that omit `duration`.
    pub default_duration: Option<f64>,
    #[serde(default)]
    pub steps: Vec<SequenceStepFileConfig>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SequenceStepFileConfig {
    pub pattern: String,
    /// Solid color `[r, g, b]` used when `pattern = "solid"`.
    pub color: Option<[u8; 3]>,
    /// Playback duration in seconds (fractional allowed). Omit for infinite hold.
    pub duration: Option<f64>,
    pub repeat: Option<RepeatValue>,
    /// Pause between repeats in seconds (fractional allowed).
    pub delay: Option<f64>,
    /// Optional solid transition fill color `[r, g, b]` before next step.
    pub fill_color: Option<[u8; 3]>,
    /// Optional transition fill pattern name (overrides `fill_color` if both set).
    pub fill_pattern: Option<String>,
    /// Transition fill hold duration in seconds (fractional allowed).
    pub fill_duration: Option<f64>,
}

/// Accepts `"once"`, `"inf"` / `"infinite"` / `"forever"`, or a positive integer `N`.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum RepeatValue {
    Count(usize),
    Text(String),
}

impl RepeatValue {
    pub fn into_repeat_count(self) -> Result<RepeatCount, String> {
        match self {
            Self::Count(0) => Err("repeat/loop count must be >= 1".into()),
            Self::Count(n) => Ok(RepeatCount::Times(n)),
            Self::Text(s) => match s.to_ascii_lowercase().as_str() {
                "inf" | "infinite" | "forever" => Ok(RepeatCount::Infinite),
                "once" => Ok(RepeatCount::Times(1)),
                other => Err(format!(
                    "invalid repeat/loop value '{other}' (expected integer >= 1 | \"once\" | \"inf\")"
                )),
            },
        }
    }
}

impl AppConfig {
    /// Parses a TOML string into `AppConfig`.
    pub fn from_toml_str(src: &str) -> Result<Self, String> {
        toml::from_str(src).map_err(|e| format!("config parse error: {e}"))
    }

    /// Loads `AppConfig` from a file path.
    pub fn load_file(path: &Path) -> Result<Self, String> {
        let src = fs::read_to_string(path)
            .map_err(|e| format!("failed to read config '{}': {e}", path.display()))?;
        Self::from_toml_str(&src)
            .map_err(|e| format!("in '{}': {e}", path.display()))
    }

    /// Applies `[matrix]` overrides onto an existing `MatrixConfig`.
    pub fn apply_matrix(&self, matrix: &mut MatrixConfig) -> Result<(), String> {
        if let Some(v) = self.matrix.width {
            matrix.width = v;
        }
        if let Some(v) = self.matrix.height {
            matrix.height = v;
        }
        if let Some(v) = self.matrix.num_channels {
            matrix.num_channels = v;
        }
        if let Some(v) = self.matrix.leds_per_channel {
            matrix.leds_per_channel = v;
        }
        if let Some(ref s) = self.matrix.scan {
            matrix.scan = ScanDirection::parse(s)?;
        }
        if let Some(ref s) = self.matrix.wiring {
            matrix.wiring = WiringOrder::parse(s)?;
        }
        if let Some(ref s) = self.matrix.origin {
            matrix.origin = Origin::parse(s)?;
        }
        if let Some(v) = self.matrix.target_fps {
            matrix.target_fps = v;
        }
        if !self.hardware.strips.is_empty() {
            let mut strips = Vec::with_capacity(self.hardware.strips.len());
            for (i, s) in self.hardware.strips.iter().enumerate() {
                let direction = match s.direction.as_deref() {
                    Some(d) => StripDirection::parse(d)
                        .map_err(|e| format!("hardware.strips[{i}]: {e}"))?,
                    None => StripDirection::Direct,
                };
                strips.push(StripSpec {
                    output: s.output.clone(),
                    leds: s.leds,
                    direction,
                });
            }
            matrix.strips = strips;
            matrix.num_channels = matrix.strips.len();
        }
        Ok(())
    }

    /// Converts `[sequence]` into a `PatternSequence` if steps are defined.
    pub fn build_sequence(&self) -> Result<Option<PatternSequence>, String> {
        let Some(ref seq) = self.sequence else {
            return Ok(None);
        };
        if seq.steps.is_empty() {
            return Ok(None);
        }

        let loop_mode = match seq.loop_mode.clone() {
            Some(v) => v.into_repeat_count()?,
            None => RepeatCount::Infinite,
        };
        let default_duration = match seq.default_duration {
            Some(secs) => Some(validate_secs(secs, "sequence.default_duration")?),
            None => None,
        };
        let multi_step = seq.steps.len() > 1;

        let mut steps = Vec::with_capacity(seq.steps.len());
        for (i, s) in seq.steps.iter().enumerate() {
            let mut pattern = PatternKind::parse(&s.pattern)
                .map_err(|e| format!("sequence.steps[{i}]: {e}"))?;
            if let (PatternKind::Solid(_), Some([r, g, b])) = (pattern, s.color) {
                pattern = PatternKind::Solid(Rgb::new(r, g, b));
            }

            let step_duration = match s.duration {
                Some(secs) => Some(validate_secs(secs, &format!("sequence.steps[{i}].duration"))?),
                None => default_duration,
            };
            let is_last = i + 1 == seq.steps.len();
            let duration = match step_duration {
                Some(d) => d,
                None if !multi_step => Duration::MAX,
                None => {
                    return Err(format!(
                        "sequence.steps[{i}] needs a `duration` (or set `sequence.default_duration`) in a multi-step sequence so later steps can run"
                    ));
                }
            };
            let repeat = match s.repeat.clone() {
                Some(v) => v
                    .into_repeat_count()
                    .map_err(|e| format!("sequence.steps[{i}]: {e}"))?,
                None => {
                    if step_duration.is_some() {
                        RepeatCount::Times(1)
                    } else {
                        RepeatCount::Infinite
                    }
                }
            };
            if multi_step && !is_last && repeat == RepeatCount::Infinite {
                return Err(format!(
                    "sequence.steps[{i}].repeat cannot be \"inf\" before the last step in a multi-step sequence"
                ));
            }
            let delay = validate_secs(s.delay.unwrap_or(0.0), &format!("sequence.steps[{i}].delay"))?;

            let fill_duration = validate_secs(
                s.fill_duration.unwrap_or(0.25),
                &format!("sequence.steps[{i}].fill_duration"),
            )?;
            let transition_fill = if let Some(ref fp) = s.fill_pattern {
                let mut pat = PatternKind::parse(fp)
                    .map_err(|e| format!("sequence.steps[{i}].fill_pattern: {e}"))?;
                if let (PatternKind::Solid(_), Some([r, g, b])) = (pat, s.fill_color) {
                    pat = PatternKind::Solid(Rgb::new(r, g, b));
                }
                Some(TransitionFill {
                    pattern: pat,
                    duration: fill_duration,
                })
            } else {
                s.fill_color
                    .map(|[r, g, b]| TransitionFill::color(Rgb::new(r, g, b), fill_duration))
            };

            steps.push(SequenceStep {
                pattern,
                duration,
                repeat,
                delay,
                transition_fill,
            });
        }

        Ok(Some(PatternSequence { steps, loop_mode }))
    }
}

fn validate_secs(secs: f64, field: &str) -> Result<Duration, String> {
    if secs < 0.0 || !secs.is_finite() {
        return Err(format!("{field} must be a finite non-negative number"));
    }
    Ok(Duration::from_secs_f64(secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_partial_config() {
        let cfg = AppConfig::from_toml_str(
            r#"
            [matrix]
            width = 48
            height = 3
            wiring = "serpentine"
            "#,
        )
        .unwrap();

        let mut matrix = MatrixConfig::default();
        cfg.apply_matrix(&mut matrix).unwrap();
        assert_eq!(matrix.width, 48);
        assert_eq!(matrix.height, 3);
        assert_eq!(matrix.wiring, WiringOrder::Serpentine);
        assert_eq!(matrix.target_fps, 50); // untouched default
    }

    #[test]
    fn parses_hardware_hex_and_color_order() {
        let cfg = AppConfig::from_toml_str(
            r#"
            [hardware]
            spi_hz = 6400000
            bit_0 = 0xE0
            bit_1 = 0xFC
            reset_bytes = 250
            color_order = "rgb"
            spi_devices = ["/dev/spidev0.0"]
            "#,
        )
        .unwrap();

        assert_eq!(cfg.hardware.bit_0, Some(0xE0));
        assert_eq!(cfg.hardware.bit_1, Some(0xFC));
        assert_eq!(
            ColorOrder::parse(cfg.hardware.color_order.as_deref().unwrap()).unwrap(),
            ColorOrder::Rgb
        );
    }

    #[test]
    fn parses_multi_step_sequence() {
        let cfg = AppConfig::from_toml_str(
            r#"
            [sequence]
            loop_mode = 2

            [[sequence.steps]]
            pattern = "rainbow"
            duration = 2.5
            repeat = 3
            delay = 0.25
            fill_color = [0, 0, 0]
            fill_duration = 0.5

            [[sequence.steps]]
            pattern = "solid"
            color = [255, 64, 0]
            duration = 1.0
            repeat = "once"
            "#,
        )
        .unwrap();

        let seq = cfg.build_sequence().unwrap().unwrap();
        assert_eq!(seq.loop_mode, RepeatCount::Times(2));
        assert_eq!(seq.steps.len(), 2);
        assert_eq!(seq.steps[0].duration, Duration::from_secs_f64(2.5));
        assert_eq!(seq.steps[0].repeat, RepeatCount::Times(3));
        assert_eq!(seq.steps[0].delay, Duration::from_secs_f64(0.25));
        assert_eq!(
            seq.steps[0].transition_fill,
            Some(TransitionFill::color(
                Rgb::BLACK,
                Duration::from_secs_f64(0.5)
            ))
        );
        assert_eq!(seq.steps[1].pattern, PatternKind::Solid(Rgb::new(255, 64, 0)));
    }

    #[test]
    fn rejects_unknown_keys() {
        let err = AppConfig::from_toml_str("[matrix]\nwidht = 10\n");
        assert!(err.is_err());
    }

    #[test]
    fn example_toml_parses_cleanly() {
        let cfg = AppConfig::from_toml_str(include_str!("../rustyled.example.toml")).unwrap();
        let mut matrix = MatrixConfig::default();
        cfg.apply_matrix(&mut matrix).unwrap();
        assert!(matrix.validate(true).is_ok());
    }

    #[test]
    fn sequence_default_duration_and_unreachable_step_checks() {
        let cfg = AppConfig::from_toml_str(
            r#"
            [sequence]
            default_duration = 3.5

            [[sequence.steps]]
            pattern = "rainbow"

            [[sequence.steps]]
            pattern = "chaser"
            duration = 1.25
            "#,
        )
        .unwrap();
        let seq = cfg.build_sequence().unwrap().unwrap();
        assert_eq!(seq.steps[0].duration, Duration::from_secs_f64(3.5));
        assert_eq!(seq.steps[0].repeat, RepeatCount::Times(1));
        assert_eq!(seq.steps[1].duration, Duration::from_secs_f64(1.25));

        // Missing duration in multi-step list without default_duration -> error
        let missing = AppConfig::from_toml_str(
            r#"
            [[sequence.steps]]
            pattern = "rainbow"
            [[sequence.steps]]
            pattern = "chaser"
            "#,
        )
        .unwrap();
        assert!(missing.build_sequence().is_err());

        // Infinite repeat before last step -> error
        let stalled = AppConfig::from_toml_str(
            r#"
            [sequence]
            default_duration = 2.0
            [[sequence.steps]]
            pattern = "rainbow"
            repeat = "inf"
            [[sequence.steps]]
            pattern = "chaser"
            "#,
        )
        .unwrap();
        assert!(stalled.build_sequence().is_err());
    }
}
