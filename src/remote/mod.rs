//! Phase 2 remote-controlled LED controller stack (`#[cfg(feature = "remote")]`).
//!
//! Splits the network daemon cleanly from Phase 1 core modules:
//! - [`ddp`]: DDP reassembly, L4 `ChaCha20-Poly1305` envelope, and async UDP receiver/sender
//! - [`telemetry`]: Unified `TelemetryHub`, Prometheus exposition, and `tracing` init
//! - [`playlist`]: `PlaylistStore` trait and in-memory procedural/raw-clip store
//! - [`api`]: `axum` + `rustls` (mTLS) REST/SSE/OpenAPI router & capability-gate middleware
//! - [`server`]: `RemoteServer` daemon orchestrating network, queue, watchdog, playback, and render loop
//! - [`client`]: `RemoteClientRenderer` implementing `FrameRenderer` for remote streaming

pub mod api;
pub mod client;
pub mod ddp;
pub mod playlist;
pub mod server;
pub mod telemetry;

use crate::framebuffer::Rgb;
use crate::protocol::{
    ControlSecurity, DdpSecurity, IdleAction, LossPolicy, DEFAULT_BUFFER_DEPTH, DEFAULT_DDP_PORT,
    DEFAULT_HTTP_PORT, DEFAULT_IDLE_HOLD_SECS, DEFAULT_IDLE_TIMEOUT_SECS, DEFAULT_LEASE_TTL_SECS,
    DEFAULT_MAX_PLAYLIST_BYTES, DEFAULT_MAX_SSE_CLIENTS, DEFAULT_METRICS_PORT,
    DEFAULT_STREAM_STALL_TIMEOUT_SECS,
};
use std::path::PathBuf;

/// Abstract source of decoded pixel frames (allows swapping DDP for DDP+FEC or WebSocket later).
pub trait FrameSource: Send {
    fn source_name(&self) -> &'static str;
    fn try_recv_frame(&mut self) -> Option<Vec<Rgb>>;
}

/// Declarative per-controller feature flags driving `501 Not Implemented` route guards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnabledFeatures {
    pub prometheus_metrics: bool,
    pub sse_telemetry: bool,
    pub swagger_ui: bool,
    pub playback: bool,
    pub raw_clips: bool,
    pub maintenance_mode: bool,
    pub self_test: bool,
}

impl Default for EnabledFeatures {
    fn default() -> Self {
        Self {
            prometheus_metrics: true,
            sse_telemetry: true,
            swagger_ui: false,
            playback: true,
            raw_clips: true,
            maintenance_mode: true,
            self_test: true,
        }
    }
}

/// Read-only transport parameters advertised in `/api/v1/capabilities`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportParams {
    pub spi_hz: u32,
    pub bit_0: u8,
    pub bit_1: u8,
    pub reset_bytes: usize,
    pub color_order: String,
}

/// Runtime settings for the remote controller server (`--serve`).
#[derive(Clone, Debug)]
pub struct RemoteServerConfig {
    pub controller_name: String,
    pub board_model: String,
    pub http_bind: String,
    pub ddp_bind: String,
    pub metrics_bind: String,
    pub control_security: ControlSecurity,
    pub ddp_security: DdpSecurity,
    pub api_token: Option<String>,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    pub client_ca: Option<PathBuf>,
    pub start_in_maintenance: bool,
    pub max_brightness: u8,
    pub buffer_depth: usize,
    pub loss_policy: LossPolicy,
    pub max_sse_clients: usize,
    pub max_playlist_bytes: usize,
    pub idle_timeout_secs: f64,
    pub idle_action: IdleAction,
    pub idle_hold_secs: f64,
    pub lease_ttl_secs: f64,
    pub stream_stall_timeout_secs: f64,
    pub prometheus_enabled: bool,
    pub log_level: String,
    pub log_format: String,
    pub log_file: Option<PathBuf>,
    pub has_power_relay: bool,
    pub color_order: String,
    pub transport_params: Option<TransportParams>,
    pub wire_time_us: u64,
    pub max_fps: u64,
    pub features: EnabledFeatures,
}

impl RemoteServerConfig {
    pub fn default_for_backend(
        is_hardware: bool,
        max_brightness: u8,
        wire_time_us: u64,
        max_fps: u64,
    ) -> Self {
        Self {
            controller_name: if is_hardware {
                "rpi5-quad-spi".into()
            } else {
                "desktop-sim".into()
            },
            board_model: if is_hardware {
                "Raspberry Pi 5".into()
            } else {
                "Desktop Simulator".into()
            },
            http_bind: format!("0.0.0.0:{DEFAULT_HTTP_PORT}"),
            ddp_bind: format!("0.0.0.0:{DEFAULT_DDP_PORT}"),
            metrics_bind: format!("127.0.0.1:{DEFAULT_METRICS_PORT}"),
            control_security: ControlSecurity::Mtls,
            ddp_security: DdpSecurity::Aead,
            api_token: None,
            tls_cert: Some(PathBuf::from("secrets/server.crt")),
            tls_key: Some(PathBuf::from("secrets/server.key")),
            client_ca: Some(PathBuf::from("secrets/ca.crt")),
            start_in_maintenance: is_hardware,
            max_brightness,
            buffer_depth: DEFAULT_BUFFER_DEPTH,
            loss_policy: LossPolicy::ApplyPartial,
            max_sse_clients: DEFAULT_MAX_SSE_CLIENTS,
            max_playlist_bytes: DEFAULT_MAX_PLAYLIST_BYTES,
            idle_timeout_secs: DEFAULT_IDLE_TIMEOUT_SECS,
            idle_action: IdleAction::Blank,
            idle_hold_secs: DEFAULT_IDLE_HOLD_SECS,
            lease_ttl_secs: DEFAULT_LEASE_TTL_SECS,
            stream_stall_timeout_secs: DEFAULT_STREAM_STALL_TIMEOUT_SECS,
            prometheus_enabled: true,
            log_level: "info".into(),
            log_format: "text".into(),
            log_file: None,
            has_power_relay: false,
            color_order: "grb".into(),
            transport_params: None,
            wire_time_us,
            max_fps,
            features: EnabledFeatures::default(),
        }
    }
}

/// Runtime settings for the remote streaming client (`--remote`).
#[derive(Clone, Debug)]
pub struct RemoteClientConfig {
    pub host: String,
    pub http_port: u16,
    pub ddp_port: u16,
    pub client_name: String,
    pub control_security: ControlSecurity,
    pub ddp_security: DdpSecurity,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    pub server_ca: Option<PathBuf>,
    pub api_token: Option<String>,
    pub allow_insecure: bool,
    pub target_fps: u64,
    pub brightness: u8,
    pub buffer_depth: usize,
    pub loss_policy: LossPolicy,
    pub log_level: String,
    pub log_format: String,
    pub log_file: Option<PathBuf>,
}
