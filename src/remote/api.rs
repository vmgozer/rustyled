//! REST/HTTPS (mTLS) control plane, SSE telemetry stream, OpenAPI 3.1 spec,
//! and declarative capability-gate (`501 Not Implemented`) middleware.
//!
//! `serde_json` and `utoipa` are strictly isolated inside `src/remote/`.

use crate::filler::PatternKind;
use crate::framebuffer::MatrixConfig;
use crate::protocol::{
    ControlSecurity, ControllerMode, DdpSecurity, IdleAction, LossPolicy, PixelFormat,
    SessionConfig, TelemetrySnapshot, AEAD_NONCE_PREFIX_LEN, AEAD_TAG_LEN, MAX_AEAD_DDP_PAYLOAD,
    MAX_PLAIN_DDP_PAYLOAD,
};
use crate::remote::ddp::{AeadSession, DdpReceiverState};
use crate::remote::playlist::{
    InMemoryPlaylistStore, PlaybackOrder, PlaylistData, PlaylistEntry, PlaylistError,
    PlaylistStore, StoredStep,
};
use crate::remote::telemetry::TelemetryHub;
use crate::remote::{EnabledFeatures, RemoteServerConfig};
use crate::sequencer::RepeatCount;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use futures_core::Stream;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::RootCertStore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use utoipa::{OpenApi, ToSchema};

/// Active writer session lease (never exposes keys on `GET /api/v1/session`).
pub struct ActiveSession {
    pub session_id: String,
    pub client_name: String,
    pub expires_at: Instant,
    pub stream_started: bool,
    pub stall_last_rx_packets: u64,
    pub stall_last_progress: Instant,
}

/// Active autonomous playback request.
#[derive(Clone, Debug)]
pub enum PlaybackRequest {
    Procedural {
        playlist_id: String,
        playlist_name: String,
        order: PlaybackOrder,
        loop_mode: RepeatCount,
        brightness: u8,
    },
    RawClip {
        playlist_id: String,
        playlist_name: String,
        loop_mode: RepeatCount,
        brightness: u8,
    },
}

/// Active self-test request.
#[derive(Clone, Debug)]
pub struct SelfTestRequest {
    pub pattern: Option<PatternKind>,
    pub playlist_id: Option<String>,
    pub duration: Duration,
    pub brightness: u8,
}

/// Commands queued from REST handlers to the render loop.
#[derive(Clone, Debug)]
pub enum ServerCommand {
    Clear,
    Reset {
        reengage_maintenance: bool,
    },
    StartStream,
    StopStream {
        blank: bool,
    },
    StartPlayback(PlaybackRequest),
    StopPlayback {
        blank: bool,
    },
    StartSelfTest(SelfTestRequest),
    EnableMaintenance {
        blank_first: bool,
    },
    DisableMaintenance,
    ReconfigureQueue {
        buffer_depth: usize,
        reset_seq: bool,
    },
}

/// Mutable server state guarded by a `std::sync::Mutex` (held briefly, never across `.await`).
pub struct ServerCore {
    pub mode: ControllerMode,
    pub output_enabled: bool,
    pub active_session: Option<ActiveSession>,
    pub session_config: SessionConfig,
    pub default_session_config: SessionConfig,
    pub active_playlist_info: Option<ActivePlaylistInfo>,
    pub playlists: InMemoryPlaylistStore,
    pub pending_commands: Vec<ServerCommand>,
    pub next_session_seq: u64,
    pub last_udp_frame_at: Option<Instant>,
    pub hold_started_at: Option<Instant>,
}

/// Shared application state passed to all `axum` handlers and background tasks.
pub struct AppState {
    pub started_at: Instant,
    pub matrix: MatrixConfig,
    pub server_cfg: RemoteServerConfig,
    pub telemetry: Arc<TelemetryHub>,
    pub ddp_state: Arc<Mutex<DdpReceiverState>>,
    pub core: Mutex<ServerCore>,
}

impl AppState {
    pub fn new(
        matrix: MatrixConfig,
        server_cfg: RemoteServerConfig,
        telemetry: Arc<TelemetryHub>,
        ddp_state: Arc<Mutex<DdpReceiverState>>,
    ) -> Self {
        let initial_mode = if server_cfg.start_in_maintenance {
            ControllerMode::Maintenance
        } else {
            ControllerMode::Idle
        };
        let output_enabled = !server_cfg.start_in_maintenance;
        let default_fps = matrix.target_fps.min(server_cfg.max_fps).max(1);
        let default_session_config = SessionConfig::default_with_limits(
            default_fps,
            server_cfg.max_brightness,
            server_cfg.buffer_depth,
            server_cfg.loss_policy,
            server_cfg.idle_timeout_secs,
            server_cfg.idle_action,
            server_cfg.idle_hold_secs,
        );
        let playlists = InMemoryPlaylistStore::new(server_cfg.max_playlist_bytes);

        Self {
            started_at: Instant::now(),
            matrix,
            server_cfg,
            telemetry,
            ddp_state,
            core: Mutex::new(ServerCore {
                mode: initial_mode,
                output_enabled,
                active_session: None,
                session_config: default_session_config.clone(),
                default_session_config,
                active_playlist_info: None,
                playlists,
                pending_commands: Vec::new(),
                next_session_seq: 1,
                last_udp_frame_at: None,
                hold_started_at: None,
            }),
        }
    }

    pub fn revoke_active_session(&self, core: &mut ServerCore) {
        core.active_session = None;
        self.telemetry.set_active_session(None);
        let mut ddp = self.ddp_state.lock().unwrap();
        ddp.active_aead = None;
        ddp.has_active_session = false;
        ddp.reset_seq_requested = true;
    }

    pub fn features(&self) -> &EnabledFeatures {
        &self.server_cfg.features
    }
}

// ============================================================================
// JSON DTOs + OpenAPI 3.1 schemas
// ============================================================================

#[derive(Serialize, ToSchema)]
pub struct ApiErrorBody {
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller: Option<String>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Vec<FieldError>>,
}

#[derive(Serialize, ToSchema)]
pub struct FieldError {
    pub field: String,
    pub message: String,
}

#[derive(Serialize, ToSchema)]
pub struct StripSummaryDto {
    pub output: String,
    pub leds: usize,
    pub direction: String,
}

#[derive(Serialize, ToSchema)]
pub struct TransportParamsDto {
    pub spi_hz: u32,
    pub bit_0: u8,
    pub bit_1: u8,
    pub reset_bytes: usize,
    pub color_order: String,
}

#[derive(Serialize, ToSchema)]
pub struct ControlSecurityDto {
    pub supported: Vec<&'static str>,
    pub enabled: bool,
    pub mode: &'static str,
    pub tls_versions: Vec<&'static str>,
}

#[derive(Serialize, ToSchema)]
pub struct DataSecurityDto {
    pub supported: Vec<&'static str>,
    pub enabled: bool,
    pub mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cipher: Option<&'static str>,
    pub nonce_bytes: usize,
    pub tag_bytes: usize,
    pub replay_window_bits: usize,
    pub max_ddp_payload_bytes: usize,
}

#[derive(Serialize, ToSchema)]
pub struct SecurityCapabilitiesDto {
    pub control: ControlSecurityDto,
    pub data: DataSecurityDto,
}

#[derive(Serialize, ToSchema)]
pub struct CapabilitiesResponse {
    pub board_model: String,
    pub controller_name: String,
    pub firmware_version: &'static str,
    pub enabled_features: BTreeMap<&'static str, bool>,
    pub width: usize,
    pub height: usize,
    pub max_leds: usize,
    pub num_channels: usize,
    pub strips: Vec<StripSummaryDto>,
    pub scan: String,
    pub wiring: String,
    pub origin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport_params: Option<TransportParamsDto>,
    pub color_order: String,
    pub max_brightness: u8,
    pub wire_time_us: u64,
    pub max_fps: u64,
    pub has_power_relay: bool,
    pub maintenance_mode_supported: bool,
    pub start_in_maintenance: bool,
    pub supported_pixel_formats: Vec<&'static str>,
    pub patterns: Vec<&'static str>,
    pub loss_policies: Vec<&'static str>,
    pub max_sse_clients: usize,
    pub playback_supported: bool,
    pub playback_kinds: Vec<&'static str>,
    pub storage_backend: &'static str,
    pub max_playlist_bytes: usize,
    pub playlist_bytes_used: usize,
    pub security: SecurityCapabilitiesDto,
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct ActivePlaylistInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub order: String,
    pub loop_mode: String,
}

#[derive(Serialize, ToSchema)]
pub struct SessionStatusResponse {
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
    pub expires_in_secs: f64,
}

#[derive(Serialize, ToSchema)]
pub struct TelemetryDto {
    pub status: &'static str,
    pub mode: &'static str,
    pub output_enabled: bool,
    pub rx_packets: u64,
    pub rx_bytes: u64,
    pub rx_frames: u64,
    pub rendered_frames: u64,
    pub gated_frames: u64,
    pub dropped_overrun: u64,
    pub dropped_incomplete: u64,
    pub partial_frames: u64,
    pub seq_gaps: u64,
    pub ooo_packets: u64,
    pub underruns: u64,
    pub queue_depth: usize,
    pub buffer_capacity: usize,
    pub measured_fps: f64,
    pub render_time_us: u64,
    pub max_fps: u64,
    pub wire_time_us: u64,
    pub active_brightness: u8,
}

impl From<TelemetrySnapshot> for TelemetryDto {
    fn from(s: TelemetrySnapshot) -> Self {
        Self {
            status: s.status.as_str(),
            mode: s.mode.as_str(),
            output_enabled: s.output_enabled,
            rx_packets: s.rx_packets,
            rx_bytes: s.rx_bytes,
            rx_frames: s.rx_frames,
            rendered_frames: s.rendered_frames,
            gated_frames: s.gated_frames,
            dropped_overrun: s.dropped_overrun,
            dropped_incomplete: s.dropped_incomplete,
            partial_frames: s.partial_frames,
            seq_gaps: s.seq_gaps,
            ooo_packets: s.ooo_packets,
            underruns: s.underruns,
            queue_depth: s.queue_depth,
            buffer_capacity: s.buffer_capacity,
            measured_fps: s.measured_fps,
            render_time_us: s.render_time_us,
            max_fps: s.max_fps,
            wire_time_us: s.wire_time_us,
            active_brightness: s.active_brightness,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct StateResponse {
    pub mode: &'static str,
    pub output_enabled: bool,
    pub uptime_secs: f64,
    pub session: SessionStatusResponse,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_playlist: Option<ActivePlaylistInfo>,
    pub telemetry: TelemetryDto,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SessionConfigDto {
    pub target_fps: u64,
    pub brightness: u8,
    pub buffer_depth: usize,
    pub loss_policy: String,
    pub pixel_format: String,
    pub idle_timeout_secs: f64,
    pub idle_action: String,
    pub idle_hold_secs: f64,
}

impl From<&SessionConfig> for SessionConfigDto {
    fn from(c: &SessionConfig) -> Self {
        Self {
            target_fps: c.target_fps,
            brightness: c.brightness,
            buffer_depth: c.buffer_depth,
            loss_policy: c.loss_policy.as_str().into(),
            pixel_format: c.pixel_format.as_str().into(),
            idle_timeout_secs: c.idle_timeout_secs,
            idle_action: c.idle_action.as_str().into(),
            idle_hold_secs: c.idle_hold_secs,
        }
    }
}

#[derive(Deserialize, ToSchema)]
pub struct CreateSessionRequest {
    pub client_name: String,
}

#[derive(Serialize, ToSchema)]
pub struct CreateSessionResponse {
    pub session_id: String,
    pub expires_in_secs: f64,
    pub ddp_security: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_key_b64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonce_prefix_b64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_tag_b64: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct RenewSessionResponse {
    pub session_id: String,
    pub expires_in_secs: f64,
    pub mode: &'static str,
    pub output_enabled: bool,
}

#[derive(Deserialize, Default, ToSchema)]
pub struct StreamStopRequest {
    #[serde(default = "default_true")]
    pub blank: bool,
}

#[derive(Deserialize, Default, ToSchema)]
pub struct MaintenanceEnableRequest {
    #[serde(default = "default_true")]
    pub blank_first: bool,
}

#[derive(Serialize, ToSchema)]
pub struct MaintenanceStatusResponse {
    pub maintenance: bool,
    pub output_enabled: bool,
    pub start_in_maintenance: bool,
}

#[derive(Serialize, ToSchema)]
pub struct OkResponse {
    pub ok: bool,
    pub mode: &'static str,
    pub output_enabled: bool,
}

#[derive(Deserialize, ToSchema)]
pub struct SelfTestRequestDto {
    pub pattern: Option<String>,
    pub playlist_id: Option<String>,
    #[serde(default = "default_self_test_secs")]
    pub duration_secs: f64,
    pub brightness: Option<u8>,
}

#[derive(Serialize, Deserialize, Clone, ToSchema)]
pub struct PlaylistStepDto {
    pub pattern: String,
    pub color: Option<[u8; 3]>,
    #[serde(default = "default_step_duration")]
    pub duration_secs: f64,
    #[serde(default = "default_repeat_one")]
    pub repeat: String,
    #[serde(default)]
    pub delay_secs: f64,
    pub fill_color: Option<[u8; 3]>,
    #[serde(default = "default_fill_duration")]
    pub fill_duration_secs: f64,
}

#[derive(Deserialize, ToSchema)]
pub struct UploadPlaylistRequest {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub steps: Vec<PlaylistStepDto>,
    pub fps: Option<u64>,
    pub width: Option<usize>,
    pub height: Option<usize>,
    pub rgb_bytes_b64: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PlaylistSummaryDto {
    pub id: String,
    pub name: String,
    pub kind: &'static str,
    pub source: &'static str,
    pub bytes: usize,
    pub duration_secs: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_count: Option<usize>,
}

#[derive(Serialize, ToSchema)]
pub struct PlaylistDetailResponse {
    pub summary: PlaylistSummaryDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<PlaylistStepDto>>,
}

#[derive(Serialize, ToSchema)]
pub struct PlaylistsListResponse {
    pub playlists: Vec<PlaylistSummaryDto>,
    pub bytes_used: usize,
    pub max_playlist_bytes: usize,
}

#[derive(Serialize, ToSchema)]
pub struct UploadPlaylistResponse {
    pub id: String,
    pub bytes: usize,
    pub bytes_used: usize,
    pub bytes_remaining: usize,
}

#[derive(Deserialize, ToSchema)]
pub struct StartPlaybackRequest {
    pub playlist_id: String,
    #[serde(default = "default_order")]
    pub order: String,
    #[serde(default = "default_loop_inf")]
    pub loop_mode: String,
    pub brightness: Option<u8>,
}

fn default_true() -> bool {
    true
}
fn default_self_test_secs() -> f64 {
    10.0
}
fn default_step_duration() -> f64 {
    5.0
}
fn default_repeat_one() -> String {
    "1".into()
}
fn default_fill_duration() -> f64 {
    0.25
}
fn default_order() -> String {
    "sequential".into()
}
fn default_loop_inf() -> String {
    "inf".into()
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "rustyled Remote LED Controller API",
        version = "2.0.0",
        description = "REST/HTTPS (mTLS) control plane for rustyled (Phase 2)"
    ),
    paths(
        get_capabilities,
        get_state,
        get_config,
        put_config,
        get_session,
        post_session,
        post_session_renew,
        delete_session,
        post_stream_start,
        post_stream_stop,
        get_playlists,
        get_playlist_by_id,
        post_playlist,
        delete_playlist,
        post_playback_start,
        post_playback_stop,
        admin_delete_session,
        admin_reset,
        admin_clear,
        admin_self_test,
        admin_get_maintenance,
        admin_enable_maintenance,
        admin_disable_maintenance,
    ),
    components(schemas(
        ApiErrorBody,
        FieldError,
        StripSummaryDto,
        TransportParamsDto,
        ControlSecurityDto,
        DataSecurityDto,
        SecurityCapabilitiesDto,
        CapabilitiesResponse,
        ActivePlaylistInfo,
        SessionStatusResponse,
        TelemetryDto,
        StateResponse,
        SessionConfigDto,
        CreateSessionRequest,
        CreateSessionResponse,
        RenewSessionResponse,
        StreamStopRequest,
        MaintenanceEnableRequest,
        MaintenanceStatusResponse,
        OkResponse,
        SelfTestRequestDto,
        PlaylistStepDto,
        UploadPlaylistRequest,
        PlaylistSummaryDto,
        PlaylistDetailResponse,
        PlaylistsListResponse,
        UploadPlaylistResponse,
        StartPlaybackRequest,
    ))
)]
pub struct ApiDoc;

// ============================================================================
// Error helpers & guards
// ============================================================================

fn error_response(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (
        status,
        Json(ApiErrorBody {
            error: code.into(),
            feature: None,
            controller: None,
            message: message.into(),
            details: None,
        }),
    )
        .into_response()
}

fn not_implemented_response(controller: &str, feature: &str) -> Response {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(ApiErrorBody {
            error: "not_implemented".into(),
            feature: Some(feature.into()),
            controller: Some(controller.into()),
            message: format!("Not implemented for {controller} controller ({feature} disabled)"),
            details: None,
        }),
    )
        .into_response()
}

fn check_feature(state: &AppState, feature: &str, enabled: bool) -> Result<(), Response> {
    if enabled {
        Ok(())
    } else {
        Err(not_implemented_response(&state.server_cfg.controller_name, feature))
    }
}

fn check_api_token(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let Some(ref expected) = state.server_cfg.api_token else {
        return Ok(());
    };
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    if supplied == Some(expected.as_str()) {
        Ok(())
    } else {
        Err(error_response(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or invalid bearer token",
        ))
    }
}

fn require_session_match(core: &ServerCore, headers: &HeaderMap) -> Result<(), Response> {
    let Some(ref active) = core.active_session else {
        return Err(error_response(
            StatusCode::NOT_FOUND,
            "no_active_session",
            "no active writer session",
        ));
    };
    let supplied = headers
        .get("x-session-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if supplied.is_empty() {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "missing_session_id",
            "X-Session-Id header is required",
        ));
    }
    if supplied != active.session_id {
        return Err(error_response(
            StatusCode::FORBIDDEN,
            "session_mismatch",
            "X-Session-Id does not match the active writer session",
        ));
    }
    Ok(())
}

fn parse_repeat_str(s: &str) -> Result<RepeatCount, String> {
    match s.to_ascii_lowercase().as_str() {
        "inf" | "infinite" | "forever" => Ok(RepeatCount::Infinite),
        "once" => Ok(RepeatCount::Times(1)),
        _ => {
            let n: usize = s
                .parse()
                .map_err(|_| format!("invalid repeat/loop '{s}' (expected N | once | inf)"))?;
            if n == 0 {
                return Err("repeat/loop count must be >= 1".into());
            }
            Ok(RepeatCount::Times(n))
        }
    }
}

fn repeat_to_str(r: RepeatCount) -> String {
    match r {
        RepeatCount::Infinite => "inf".into(),
        RepeatCount::Times(1) => "once".into(),
        RepeatCount::Times(n) => n.to_string(),
    }
}

fn session_status_from_core(core: &ServerCore) -> SessionStatusResponse {
    if let Some(ref s) = core.active_session {
        let now = Instant::now();
        let remaining = s.expires_at.saturating_duration_since(now).as_secs_f64();
        SessionStatusResponse {
            active: true,
            session_id: Some(s.session_id.clone()),
            client_name: Some(s.client_name.clone()),
            expires_in_secs: remaining,
        }
    } else {
        SessionStatusResponse {
            active: false,
            session_id: None,
            client_name: None,
            expires_in_secs: 0.0,
        }
    }
}

fn playlist_summary(entry: &PlaylistEntry) -> PlaylistSummaryDto {
    PlaylistSummaryDto {
        id: entry.id.clone(),
        name: entry.name.clone(),
        kind: entry.data.kind_str(),
        source: entry.source.as_str(),
        bytes: entry.data.byte_size(),
        duration_secs: entry.data.duration_secs(),
        frame_count: entry.data.frame_count(),
    }
}

// ============================================================================
// Route handlers
// ============================================================================

#[utoipa::path(
    get,
    path = "/api/v1/capabilities",
    responses((status = 200, body = CapabilitiesResponse))
)]
async fn get_capabilities(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let core = state.core.lock().unwrap();
    let f = state.features();
    let mut enabled_features = BTreeMap::new();
    enabled_features.insert("prometheus_metrics", f.prometheus_metrics);
    enabled_features.insert("sse_telemetry", f.sse_telemetry);
    enabled_features.insert("swagger_ui", f.swagger_ui);
    enabled_features.insert("playback", f.playback);
    enabled_features.insert("raw_clips", f.raw_clips);
    enabled_features.insert("maintenance_mode", f.maintenance_mode);
    enabled_features.insert("self_test", f.self_test);

    let strips = if !state.matrix.strips.is_empty() {
        state
            .matrix
            .strips
            .iter()
            .map(|s| StripSummaryDto {
                output: s.output.clone(),
                leds: s.leds,
                direction: s.direction.as_str().into(),
            })
            .collect()
    } else {
        (0..state.matrix.num_channels)
            .map(|i| StripSummaryDto {
                output: format!("ch{i}"),
                leds: state.matrix.leds_per_channel,
                direction: "direct".into(),
            })
            .collect()
    };

    let transport_params = state
        .server_cfg
        .transport_params
        .as_ref()
        .map(|tp| TransportParamsDto {
            spi_hz: tp.spi_hz,
            bit_0: tp.bit_0,
            bit_1: tp.bit_1,
            reset_bytes: tp.reset_bytes,
            color_order: tp.color_order.clone(),
        });

    let mut playback_kinds = Vec::new();
    if f.playback {
        playback_kinds.push("procedural");
        if f.raw_clips {
            playback_kinds.push("raw_clips");
        }
    }

    let control_enabled = state.server_cfg.control_security == ControlSecurity::Mtls;
    let ddp_enabled = state.server_cfg.ddp_security == DdpSecurity::Aead;

    Json(CapabilitiesResponse {
        board_model: state.server_cfg.board_model.clone(),
        controller_name: state.server_cfg.controller_name.clone(),
        firmware_version: env!("CARGO_PKG_VERSION"),
        enabled_features,
        width: state.matrix.width,
        height: state.matrix.height,
        max_leds: state.matrix.logical_pixels(),
        num_channels: state.matrix.effective_num_channels(),
        strips,
        scan: state.matrix.scan.to_string(),
        wiring: state.matrix.wiring.to_string(),
        origin: state.matrix.origin.to_string(),
        transport_params,
        color_order: state.server_cfg.color_order.clone(),
        max_brightness: state.server_cfg.max_brightness,
        wire_time_us: state.server_cfg.wire_time_us,
        max_fps: state.server_cfg.max_fps,
        has_power_relay: state.server_cfg.has_power_relay,
        maintenance_mode_supported: f.maintenance_mode,
        start_in_maintenance: state.server_cfg.start_in_maintenance,
        supported_pixel_formats: vec!["rgb24"],
        patterns: vec!["rainbow", "matrix-test", "chaser", "gradient", "solid"],
        loss_policies: vec!["apply-partial", "drop-incomplete"],
        max_sse_clients: state.server_cfg.max_sse_clients,
        playback_supported: f.playback,
        playback_kinds,
        storage_backend: "memory",
        max_playlist_bytes: state.server_cfg.max_playlist_bytes,
        playlist_bytes_used: core.playlists.bytes_used(),
        security: SecurityCapabilitiesDto {
            control: ControlSecurityDto {
                supported: vec!["mtls", "plain"],
                enabled: control_enabled,
                mode: state.server_cfg.control_security.as_str(),
                tls_versions: if control_enabled { vec!["1.3"] } else { vec![] },
            },
            data: DataSecurityDto {
                supported: vec!["aead", "plain"],
                enabled: ddp_enabled,
                mode: state.server_cfg.ddp_security.as_str(),
                cipher: if ddp_enabled {
                    Some("chacha20-poly1305")
                } else {
                    None
                },
                nonce_bytes: if ddp_enabled { 12 } else { 0 },
                tag_bytes: if ddp_enabled { AEAD_TAG_LEN } else { 0 },
                replay_window_bits: if ddp_enabled { 64 } else { 0 },
                max_ddp_payload_bytes: if ddp_enabled {
                    MAX_AEAD_DDP_PAYLOAD
                } else {
                    MAX_PLAIN_DDP_PAYLOAD
                },
            },
        },
    })
    .into_response()
}

#[utoipa::path(
    get,
    path = "/api/v1/state",
    responses((status = 200, body = StateResponse))
)]
async fn get_state(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let core = state.core.lock().unwrap();
    let snap = state.telemetry.snapshot();
    Json(StateResponse {
        mode: core.mode.as_str(),
        output_enabled: core.output_enabled,
        uptime_secs: state.started_at.elapsed().as_secs_f64(),
        session: session_status_from_core(&core),
        active_playlist: core.active_playlist_info.clone(),
        telemetry: snap.into(),
    })
    .into_response()
}

#[utoipa::path(
    get,
    path = "/api/v1/config",
    responses((status = 200, body = SessionConfigDto))
)]
async fn get_config(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let core = state.core.lock().unwrap();
    Json(SessionConfigDto::from(&core.session_config)).into_response()
}

#[utoipa::path(
    put,
    path = "/api/v1/config",
    request_body = SessionConfigDto,
    responses(
        (status = 200, body = SessionConfigDto),
        (status = 422, body = ApiErrorBody)
    )
)]
async fn put_config(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<SessionConfigDto>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    if let Err(r) = require_session_match(&core, &headers) {
        return r;
    }

    let mut parse_errors = Vec::new();
    let loss_policy = match LossPolicy::parse(&body.loss_policy) {
        Ok(v) => v,
        Err(e) => {
            parse_errors.push(FieldError {
                field: "loss_policy".into(),
                message: e,
            });
            LossPolicy::ApplyPartial
        }
    };
    let pixel_format = match PixelFormat::parse(&body.pixel_format) {
        Ok(v) => v,
        Err(e) => {
            parse_errors.push(FieldError {
                field: "pixel_format".into(),
                message: e,
            });
            PixelFormat::Rgb24
        }
    };
    let idle_action = match IdleAction::parse(&body.idle_action) {
        Ok(v) => v,
        Err(e) => {
            parse_errors.push(FieldError {
                field: "idle_action".into(),
                message: e,
            });
            IdleAction::Blank
        }
    };

    let candidate = SessionConfig {
        target_fps: body.target_fps,
        brightness: body.brightness,
        buffer_depth: body.buffer_depth,
        loss_policy,
        pixel_format,
        idle_timeout_secs: body.idle_timeout_secs,
        idle_action,
        idle_hold_secs: body.idle_hold_secs,
    };

    if let Err(errs) = candidate.validate(state.server_cfg.max_fps, state.server_cfg.max_brightness)
    {
        for (field, message) in errs {
            parse_errors.push(FieldError { field, message });
        }
    }

    if !parse_errors.is_empty() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(ApiErrorBody {
                error: "validation_error".into(),
                feature: None,
                controller: None,
                message: "invalid session configuration".into(),
                details: Some(parse_errors),
            }),
        )
            .into_response();
    }

    let reset_queue = core.session_config.requires_queue_reset(&candidate);
    core.session_config = candidate.clone();
    state.telemetry.set_brightness(candidate.brightness);

    {
        let mut ddp = state.ddp_state.lock().unwrap();
        ddp.loss_policy = candidate.loss_policy;
        if reset_queue {
            ddp.reset_seq_requested = true;
        }
    }

    if reset_queue {
        core.pending_commands.push(ServerCommand::ReconfigureQueue {
            buffer_depth: candidate.buffer_depth,
            reset_seq: true,
        });
    }

    Json(SessionConfigDto::from(&candidate)).into_response()
}

#[utoipa::path(
    get,
    path = "/api/v1/session",
    responses((status = 200, body = SessionStatusResponse))
)]
async fn get_session(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let core = state.core.lock().unwrap();
    Json(session_status_from_core(&core)).into_response()
}

#[utoipa::path(
    post,
    path = "/api/v1/session",
    request_body = CreateSessionRequest,
    responses(
        (status = 200, body = CreateSessionResponse),
        (status = 409, body = ApiErrorBody)
    )
)]
async fn post_session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<CreateSessionRequest>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    if let Some(ref existing) = core.active_session {
        return (
            StatusCode::CONFLICT,
            Json(ApiErrorBody {
                error: "session_busy".into(),
                feature: None,
                controller: None,
                message: format!(
                    "active session '{}' held by '{}'",
                    existing.session_id, existing.client_name
                ),
                details: None,
            }),
        )
            .into_response();
    }

    let mut rand_id = [0u8; 8];
    if let Err(e) = getrandom::getrandom(&mut rand_id) {
        return error_response(StatusCode::INTERNAL_SERVER_ERROR, "rng_error", e.to_string());
    }
    let seq = core.next_session_seq;
    core.next_session_seq += 1;
    let session_id = format!(
        "s-{seq}-{:02x}{:02x}{:02x}{:02x}",
        rand_id[0], rand_id[1], rand_id[2], rand_id[3]
    );
    let ttl = Duration::from_secs_f64(state.server_cfg.lease_ttl_secs.max(1.0));
    let now = Instant::now();

    let (key_b64, prefix_b64, tag_b64) = match state.server_cfg.ddp_security {
        DdpSecurity::Aead => {
            let aead = match AeadSession::generate() {
                Ok(a) => a,
                Err(e) => {
                    return error_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "rng_error",
                        e.to_string(),
                    )
                }
            };
            let kb = B64.encode(aead.key);
            let pb = B64.encode(&aead.nonce_prefix[..AEAD_NONCE_PREFIX_LEN]);
            let tb = B64.encode(aead.session_tag);
            let mut ddp = state.ddp_state.lock().unwrap();
            ddp.active_aead = Some(aead);
            ddp.has_active_session = true;
            ddp.reset_seq_requested = true;
            (Some(kb), Some(pb), Some(tb))
        }
        DdpSecurity::Plain => {
            let mut ddp = state.ddp_state.lock().unwrap();
            ddp.active_aead = None;
            ddp.has_active_session = true;
            ddp.reset_seq_requested = true;
            (None, None, None)
        }
    };

    core.active_session = Some(ActiveSession {
        session_id: session_id.clone(),
        client_name: body.client_name.clone(),
        expires_at: now + ttl,
        stream_started: false,
        stall_last_rx_packets: state.telemetry.rx_packets(),
        stall_last_progress: now,
    });
    state.telemetry.set_active_session(Some(&body.client_name));
    tracing::info!(session_id = %session_id, client_name = %body.client_name, "acquired writer session");

    Json(CreateSessionResponse {
        session_id,
        expires_in_secs: ttl.as_secs_f64(),
        ddp_security: state.server_cfg.ddp_security.as_str(),
        session_key_b64: key_b64,
        nonce_prefix_b64: prefix_b64,
        session_tag_b64: tag_b64,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/api/v1/session/renew",
    responses(
        (status = 200, body = RenewSessionResponse),
        (status = 403, body = ApiErrorBody),
        (status = 404, body = ApiErrorBody)
    )
)]
async fn post_session_renew(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    if let Err(r) = require_session_match(&core, &headers) {
        return r;
    }
    let ttl = Duration::from_secs_f64(state.server_cfg.lease_ttl_secs.max(1.0));
    let mode = core.mode;
    let output_enabled = core.output_enabled;
    // Deliberately does NOT touch last_udp_frame_at or stall_last_progress!
    let session = core.active_session.as_mut().unwrap();
    session.expires_at = Instant::now() + ttl;
    Json(RenewSessionResponse {
        session_id: session.session_id.clone(),
        expires_in_secs: ttl.as_secs_f64(),
        mode: mode.as_str(),
        output_enabled,
    })
    .into_response()
}

#[utoipa::path(
    delete,
    path = "/api/v1/session",
    responses((status = 200, body = OkResponse))
)]
async fn delete_session(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    if let Err(r) = require_session_match(&core, &headers) {
        return r;
    }
    state.revoke_active_session(&mut core);
    if core.mode == ControllerMode::Streaming {
        core.pending_commands
            .push(ServerCommand::StopStream { blank: true });
    }
    Json(OkResponse {
        ok: true,
        mode: core.mode.as_str(),
        output_enabled: core.output_enabled,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/api/v1/stream/start",
    responses(
        (status = 200, body = OkResponse),
        (status = 423, body = ApiErrorBody)
    )
)]
async fn post_stream_start(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    if let Err(r) = require_session_match(&core, &headers) {
        return r;
    }
    if core.mode == ControllerMode::Maintenance {
        return error_response(
            StatusCode::LOCKED,
            "maintenance_mode",
            "controller is in maintenance mode (outputs interlocked)",
        );
    }
    let rx_now = state.telemetry.rx_packets();
    let now = Instant::now();
    if let Some(ref mut s) = core.active_session {
        s.stream_started = true;
        s.stall_last_rx_packets = rx_now;
        s.stall_last_progress = now;
    }
    core.last_udp_frame_at = Some(now);
    core.hold_started_at = None;
    core.pending_commands.push(ServerCommand::StartStream);
    Json(OkResponse {
        ok: true,
        mode: ControllerMode::Streaming.as_str(),
        output_enabled: core.output_enabled,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/api/v1/stream/stop",
    request_body = StreamStopRequest,
    responses((status = 200, body = OkResponse))
)]
async fn post_stream_stop(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Option<Json<StreamStopRequest>>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    if let Err(r) = require_session_match(&core, &headers) {
        return r;
    }
    if let Some(ref mut s) = core.active_session {
        s.stream_started = false;
    }
    let blank = body.map(|b| b.blank).unwrap_or(true);
    core.pending_commands
        .push(ServerCommand::StopStream { blank });
    let mode_after = if core.mode == ControllerMode::Maintenance {
        ControllerMode::Maintenance
    } else {
        ControllerMode::Idle
    };
    Json(OkResponse {
        ok: true,
        mode: mode_after.as_str(),
        output_enabled: core.output_enabled,
    })
    .into_response()
}

#[utoipa::path(
    get,
    path = "/api/v1/playlists",
    responses((status = 200, body = PlaylistsListResponse))
)]
async fn get_playlists(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "playback", state.features().playback) {
        return r;
    }
    let core = state.core.lock().unwrap();
    let list = core.playlists.list().into_iter().map(playlist_summary).collect();
    Json(PlaylistsListResponse {
        playlists: list,
        bytes_used: core.playlists.bytes_used(),
        max_playlist_bytes: core.playlists.max_bytes(),
    })
    .into_response()
}

#[utoipa::path(
    get,
    path = "/api/v1/playlists/{id}",
    params(("id" = String, Path, description = "Playlist ID")),
    responses(
        (status = 200, body = PlaylistDetailResponse),
        (status = 404, body = ApiErrorBody)
    )
)]
async fn get_playlist_by_id(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "playback", state.features().playback) {
        return r;
    }
    let core = state.core.lock().unwrap();
    let Some(entry) = core.playlists.get(&id) else {
        return error_response(StatusCode::NOT_FOUND, "not_found", "playlist not found");
    };
    let steps = match &entry.data {
        PlaylistData::Procedural { steps } => Some(
            steps
                .iter()
                .map(|s| PlaylistStepDto {
                    pattern: s.pattern.clone(),
                    color: s.color,
                    duration_secs: s.duration_secs,
                    repeat: repeat_to_str(s.repeat),
                    delay_secs: s.delay_secs,
                    fill_color: s.fill_color,
                    fill_duration_secs: s.fill_duration_secs,
                })
                .collect(),
        ),
        PlaylistData::RawClip { .. } => None,
    };
    Json(PlaylistDetailResponse {
        summary: playlist_summary(entry),
        steps,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/api/v1/playlists",
    request_body = UploadPlaylistRequest,
    responses(
        (status = 201, body = UploadPlaylistResponse),
        (status = 413, body = ApiErrorBody),
        (status = 422, body = ApiErrorBody)
    )
)]
async fn post_playlist(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<UploadPlaylistRequest>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "playback", state.features().playback) {
        return r;
    }
    let data = match body.kind.to_ascii_lowercase().as_str() {
        "procedural" => {
            let mut steps = Vec::with_capacity(body.steps.len());
            for s in body.steps {
                let repeat = match parse_repeat_str(&s.repeat) {
                    Ok(r) => r,
                    Err(e) => return error_response(StatusCode::UNPROCESSABLE_ENTITY, "invalid", e),
                };
                steps.push(StoredStep {
                    pattern: s.pattern,
                    color: s.color,
                    duration_secs: s.duration_secs,
                    repeat,
                    delay_secs: s.delay_secs,
                    fill_color: s.fill_color,
                    fill_duration_secs: s.fill_duration_secs,
                });
            }
            PlaylistData::Procedural { steps }
        }
        "raw_clip" => {
            if let Err(r) = check_feature(&state, "raw_clips", state.features().raw_clips) {
                return r;
            }
            let Some(b64) = body.rgb_bytes_b64 else {
                return error_response(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid",
                    "raw_clip requires rgb_bytes_b64",
                );
            };
            let rgb_bytes = match B64.decode(b64.trim()) {
                Ok(b) => b,
                Err(e) => {
                    return error_response(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid",
                        format!("invalid base64 rgb_bytes_b64: {e}"),
                    )
                }
            };
            PlaylistData::RawClip {
                fps: body.fps.unwrap_or(state.matrix.target_fps),
                width: body.width.unwrap_or(state.matrix.width),
                height: body.height.unwrap_or(state.matrix.height),
                rgb_bytes,
            }
        }
        other => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid",
                format!("unknown playlist kind '{other}' (expected: procedural | raw_clip)"),
            )
        }
    };

    let mut core = state.core.lock().unwrap();
    match core.playlists.insert(body.name, data) {
        Ok(entry) => {
            let bytes = entry.data.byte_size();
            let used = core.playlists.bytes_used();
            let max = core.playlists.max_bytes();
            (
                StatusCode::CREATED,
                Json(UploadPlaylistResponse {
                    id: entry.id,
                    bytes,
                    bytes_used: used,
                    bytes_remaining: max.saturating_sub(used),
                }),
            )
                .into_response()
        }
        Err(PlaylistError::TooLarge { requested, available }) => error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            format!("playlist requires {requested} bytes, only {available} bytes available"),
        ),
        Err(PlaylistError::Invalid(msg)) => {
            error_response(StatusCode::UNPROCESSABLE_ENTITY, "invalid", msg)
        }
        Err(PlaylistError::NotFound) => error_response(StatusCode::NOT_FOUND, "not_found", "not found"),
    }
}

#[utoipa::path(
    delete,
    path = "/api/v1/playlists/{id}",
    params(("id" = String, Path, description = "Playlist ID")),
    responses((status = 200, body = OkResponse))
)]
async fn delete_playlist(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "playback", state.features().playback) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    match core.playlists.remove(&id) {
        Ok(_) => Json(OkResponse {
            ok: true,
            mode: core.mode.as_str(),
            output_enabled: core.output_enabled,
        })
        .into_response(),
        Err(PlaylistError::NotFound) => {
            error_response(StatusCode::NOT_FOUND, "not_found", "playlist not found")
        }
        Err(PlaylistError::Invalid(msg)) => error_response(StatusCode::BAD_REQUEST, "invalid", msg),
        Err(PlaylistError::TooLarge { .. }) => {
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal", "unexpected error")
        }
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/playback/start",
    request_body = StartPlaybackRequest,
    responses(
        (status = 200, body = OkResponse),
        (status = 423, body = ApiErrorBody)
    )
)]
async fn post_playback_start(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<StartPlaybackRequest>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "playback", state.features().playback) {
        return r;
    }
    let order = match PlaybackOrder::parse(&body.order) {
        Ok(o) => o,
        Err(e) => return error_response(StatusCode::UNPROCESSABLE_ENTITY, "invalid", e),
    };
    let loop_mode = match parse_repeat_str(&body.loop_mode) {
        Ok(l) => l,
        Err(e) => return error_response(StatusCode::UNPROCESSABLE_ENTITY, "invalid", e),
    };
    let mut core = state.core.lock().unwrap();
    if core.mode == ControllerMode::Maintenance {
        return error_response(
            StatusCode::LOCKED,
            "maintenance_mode",
            "controller is in maintenance mode (outputs interlocked)",
        );
    }
    let Some(entry) = core.playlists.get(&body.playlist_id) else {
        return error_response(StatusCode::NOT_FOUND, "not_found", "playlist not found");
    };
    let brightness = body
        .brightness
        .unwrap_or(core.session_config.brightness)
        .min(state.server_cfg.max_brightness);
    let req = match &entry.data {
        PlaylistData::Procedural { .. } => PlaybackRequest::Procedural {
            playlist_id: entry.id.clone(),
            playlist_name: entry.name.clone(),
            order,
            loop_mode,
            brightness,
        },
        PlaylistData::RawClip { .. } => PlaybackRequest::RawClip {
            playlist_id: entry.id.clone(),
            playlist_name: entry.name.clone(),
            loop_mode,
            brightness,
        },
    };
    core.active_playlist_info = Some(ActivePlaylistInfo {
        id: entry.id.clone(),
        name: entry.name.clone(),
        kind: entry.data.kind_str().into(),
        order: order.as_str().into(),
        loop_mode: repeat_to_str(loop_mode),
    });
    core.pending_commands
        .push(ServerCommand::StartPlayback(req));
    Json(OkResponse {
        ok: true,
        mode: ControllerMode::Playback.as_str(),
        output_enabled: core.output_enabled,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/api/v1/playback/stop",
    request_body = StreamStopRequest,
    responses((status = 200, body = OkResponse))
)]
async fn post_playback_stop(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Option<Json<StreamStopRequest>>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "playback", state.features().playback) {
        return r;
    }
    let blank = body.map(|b| b.blank).unwrap_or(true);
    let mut core = state.core.lock().unwrap();
    core.active_playlist_info = None;
    core.pending_commands
        .push(ServerCommand::StopPlayback { blank });
    let mode_after = if core.mode == ControllerMode::Maintenance {
        ControllerMode::Maintenance
    } else {
        ControllerMode::Idle
    };
    Json(OkResponse {
        ok: true,
        mode: mode_after.as_str(),
        output_enabled: core.output_enabled,
    })
    .into_response()
}

#[utoipa::path(
    delete,
    path = "/api/v1/admin/session/{id}",
    params(("id" = String, Path, description = "Active session ID to terminate")),
    responses((status = 200, body = OkResponse))
)]
async fn admin_delete_session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    match core.active_session.as_ref().map(|s| s.session_id.as_str()) {
        Some(active_id) if active_id == id => {
            tracing::warn!(session_id = %id, "admin force-terminated active session");
            state.revoke_active_session(&mut core);
            core.pending_commands
                .push(ServerCommand::StopStream { blank: true });
            Json(OkResponse {
                ok: true,
                mode: core.mode.as_str(),
                output_enabled: core.output_enabled,
            })
            .into_response()
        }
        Some(_) => error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            "session ID does not match active session",
        ),
        None => error_response(StatusCode::NOT_FOUND, "no_active_session", "no active session"),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/reset",
    responses((status = 200, body = OkResponse))
)]
async fn admin_reset(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    state.revoke_active_session(&mut core);
    core.session_config = core.default_session_config.clone();
    core.active_playlist_info = None;
    let reengage = state.server_cfg.start_in_maintenance;
    core.pending_commands.push(ServerCommand::Reset {
        reengage_maintenance: reengage,
    });
    let mode_after = if reengage {
        ControllerMode::Maintenance
    } else {
        ControllerMode::Idle
    };
    Json(OkResponse {
        ok: true,
        mode: mode_after.as_str(),
        output_enabled: !reengage,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/clear",
    responses((status = 200, body = OkResponse))
)]
async fn admin_clear(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    core.pending_commands.push(ServerCommand::Clear);
    Json(OkResponse {
        ok: true,
        mode: core.mode.as_str(),
        output_enabled: core.output_enabled,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/self-test",
    request_body = SelfTestRequestDto,
    responses(
        (status = 200, body = OkResponse),
        (status = 423, body = ApiErrorBody)
    )
)]
async fn admin_self_test(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<SelfTestRequestDto>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "self_test", state.features().self_test) {
        return r;
    }
    if !body.duration_secs.is_finite() || body.duration_secs <= 0.0 {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            "duration_secs must be a positive finite number",
        );
    }
    let pattern = match body.pattern.as_deref() {
        Some(p) => match PatternKind::parse(p) {
            Ok(pk) => Some(pk),
            Err(e) => return error_response(StatusCode::UNPROCESSABLE_ENTITY, "invalid", e),
        },
        None => None,
    };
    let mut core = state.core.lock().unwrap();
    if core.mode == ControllerMode::Maintenance {
        return error_response(
            StatusCode::LOCKED,
            "maintenance_mode",
            "controller is in maintenance mode (outputs interlocked)",
        );
    }
    if pattern.is_none() && body.playlist_id.is_none() {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            "self-test requires either pattern or playlist_id",
        );
    }
    let brightness = body
        .brightness
        .unwrap_or(core.session_config.brightness)
        .min(state.server_cfg.max_brightness);
    core.pending_commands
        .push(ServerCommand::StartSelfTest(SelfTestRequest {
            pattern,
            playlist_id: body.playlist_id,
            duration: Duration::from_secs_f64(body.duration_secs),
            brightness,
        }));
    Json(OkResponse {
        ok: true,
        mode: ControllerMode::SelfTest.as_str(),
        output_enabled: core.output_enabled,
    })
    .into_response()
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/maintenance",
    responses((status = 200, body = MaintenanceStatusResponse))
)]
async fn admin_get_maintenance(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "maintenance_mode", state.features().maintenance_mode) {
        return r;
    }
    let core = state.core.lock().unwrap();
    Json(MaintenanceStatusResponse {
        maintenance: core.mode == ControllerMode::Maintenance,
        output_enabled: core.output_enabled,
        start_in_maintenance: state.server_cfg.start_in_maintenance,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/maintenance/enable",
    request_body = MaintenanceEnableRequest,
    responses((status = 200, body = MaintenanceStatusResponse))
)]
async fn admin_enable_maintenance(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Option<Json<MaintenanceEnableRequest>>,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "maintenance_mode", state.features().maintenance_mode) {
        return r;
    }
    let blank_first = body.map(|b| b.blank_first).unwrap_or(true);
    let mut core = state.core.lock().unwrap();
    core.mode = ControllerMode::Maintenance;
    core.output_enabled = false;
    core.pending_commands
        .push(ServerCommand::EnableMaintenance { blank_first });
    state.telemetry.set_mode(ControllerMode::Maintenance, false);
    tracing::info!(blank_first, "maintenance mode ENGAGED (physical outputs interlocked)");
    Json(MaintenanceStatusResponse {
        maintenance: true,
        output_enabled: false,
        start_in_maintenance: state.server_cfg.start_in_maintenance,
    })
    .into_response()
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/maintenance/disable",
    responses((status = 200, body = MaintenanceStatusResponse))
)]
async fn admin_disable_maintenance(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "maintenance_mode", state.features().maintenance_mode) {
        return r;
    }
    let mut core = state.core.lock().unwrap();
    core.mode = ControllerMode::Idle;
    core.output_enabled = true;
    core.pending_commands.push(ServerCommand::DisableMaintenance);
    state.telemetry.set_mode(ControllerMode::Idle, true);
    tracing::warn!("maintenance mode DISABLED — physical outputs are now LIVE");
    Json(MaintenanceStatusResponse {
        maintenance: false,
        output_enabled: true,
        start_in_maintenance: state.server_cfg.start_in_maintenance,
    })
    .into_response()
}

async fn get_openapi_json() -> Response {
    Json(ApiDoc::openapi()).into_response()
}

async fn get_docs_stub(State(state): State<Arc<AppState>>) -> Response {
    not_implemented_response(&state.server_cfg.controller_name, "swagger_ui")
}

async fn get_metrics_stub(State(state): State<Arc<AppState>>) -> Response {
    if !state.features().prometheus_metrics {
        return not_implemented_response(&state.server_cfg.controller_name, "prometheus_metrics");
    }
    error_response(
        StatusCode::NOT_FOUND,
        "separate_port",
        format!(
            "Prometheus metrics are served on the internal scrape port ({})",
            state.server_cfg.metrics_bind
        ),
    )
}

async fn get_metrics_prom(State(state): State<Arc<AppState>>) -> Response {
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        state.telemetry.render_prometheus(),
    )
        .into_response()
}

// ============================================================================
// SSE telemetry stream (stream health only — NEVER emits auth failures)
// ============================================================================

struct SseSlotGuard {
    telemetry: Arc<TelemetryHub>,
}

impl Drop for SseSlotGuard {
    fn drop(&mut self) {
        self.telemetry.release_sse_slot();
    }
}

struct TelemetrySseStream {
    rx: mpsc::Receiver<String>,
    _guard: SseSlotGuard,
}

impl Stream for TelemetrySseStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        match this.rx.poll_recv(cx) {
            Poll::Ready(Some(data)) => Poll::Ready(Some(Ok(Event::default().data(data)))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

async fn get_telemetry_sse(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(r) = check_api_token(&state, &headers) {
        return r;
    }
    if let Err(r) = check_feature(&state, "sse_telemetry", state.features().sse_telemetry) {
        return r;
    }
    let max_clients = state.server_cfg.max_sse_clients;
    if !state.telemetry.try_acquire_sse_slot(max_clients) {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "sse_full",
            format!("max_sse_clients ({max_clients}) reached"),
        );
    }

    let (tx, rx) = mpsc::channel::<String>(16);
    let telemetry = Arc::clone(&state.telemetry);
    let mut alerts = state.telemetry.subscribe_alerts();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(500));
        loop {
            let snap = tokio::select! {
                _ = interval.tick() => telemetry.snapshot(),
                res = alerts.recv() => match res {
                    Ok(s) => s,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => telemetry.snapshot(),
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
            };
            let dto: TelemetryDto = snap.into();
            if let Ok(json) = serde_json::to_string(&dto) {
                if tx.send(json).await.is_err() {
                    break;
                }
            }
        }
    });

    let stream = TelemetrySseStream {
        rx,
        _guard: SseSlotGuard {
            telemetry: Arc::clone(&state.telemetry),
        },
    };
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

// ============================================================================
// Routers
// ============================================================================

pub fn build_control_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/v1/capabilities", get(get_capabilities))
        .route("/api/v1/state", get(get_state))
        .route("/api/v1/config", get(get_config).put(put_config))
        .route(
            "/api/v1/session",
            get(get_session).post(post_session).delete(delete_session),
        )
        .route("/api/v1/session/renew", post(post_session_renew))
        .route("/api/v1/stream/start", post(post_stream_start))
        .route("/api/v1/stream/stop", post(post_stream_stop))
        .route("/api/v1/playlists", get(get_playlists).post(post_playlist))
        .route(
            "/api/v1/playlists/{id}",
            get(get_playlist_by_id).delete(delete_playlist),
        )
        .route("/api/v1/playback/start", post(post_playback_start))
        .route("/api/v1/playback/stop", post(post_playback_stop))
        .route("/api/v1/telemetry", get(get_telemetry_sse))
        .route("/api/v1/openapi.json", get(get_openapi_json))
        .route("/docs", get(get_docs_stub))
        .route("/metrics", get(get_metrics_stub))
        .route("/api/v1/admin/session/{id}", delete(admin_delete_session))
        .route("/api/v1/admin/reset", post(admin_reset))
        .route("/api/v1/admin/clear", post(admin_clear))
        .route("/api/v1/admin/self-test", post(admin_self_test))
        .route("/api/v1/admin/maintenance", get(admin_get_maintenance))
        .route(
            "/api/v1/admin/maintenance/enable",
            post(admin_enable_maintenance),
        )
        .route(
            "/api/v1/admin/maintenance/disable",
            post(admin_disable_maintenance),
        )
        .with_state(state)
}

pub fn build_metrics_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/metrics", get(get_metrics_prom))
        .with_state(state)
}

// ============================================================================
// Pure-Rust TLS 1.3 mTLS config builders (`rustls-rustcrypto`)
// ============================================================================

fn load_certs(path: &std::path::Path) -> io::Result<Vec<CertificateDer<'static>>> {
    let iter = CertificateDer::pem_file_iter(path)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("PEM certs '{}': {e}", path.display())))?;
    let mut certs = Vec::new();
    for item in iter {
        let cert = item.map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("bad cert in '{}': {e}", path.display()),
            )
        })?;
        certs.push(cert);
    }
    if certs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("no certificates found in '{}'", path.display()),
        ));
    }
    Ok(certs)
}

fn load_private_key(path: &std::path::Path) -> io::Result<PrivateKeyDer<'static>> {
    PrivateKeyDer::from_pem_file(path).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("PEM private key '{}': {e}", path.display()),
        )
    })
}

/// Builds a mutual-TLS 1.3 server config using the pure-Rust `rustls-rustcrypto` provider.
pub fn build_mtls_server_config(
    cert_path: &std::path::Path,
    key_path: &std::path::Path,
    client_ca_path: &std::path::Path,
) -> io::Result<Arc<rustls::ServerConfig>> {
    let provider = Arc::new(rustls_rustcrypto::provider());
    let server_certs = load_certs(cert_path)?;
    let server_key = load_private_key(key_path)?;
    let ca_certs = load_certs(client_ca_path)?;

    let mut roots = RootCertStore::empty();
    for c in ca_certs {
        roots
            .add(c)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("client CA: {e}")))?;
    }

    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
        .build()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("client verifier: {e}")))?;

    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| io::Error::other(format!("TLS 1.3 config: {e}")))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(server_certs, server_key)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("server cert/key: {e}")))?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

/// Builds a mutual-TLS 1.3 client config using the pure-Rust `rustls-rustcrypto` provider.
pub fn build_mtls_client_config(
    cert_path: &std::path::Path,
    key_path: &std::path::Path,
    server_ca_path: &std::path::Path,
) -> io::Result<Arc<rustls::ClientConfig>> {
    let provider = Arc::new(rustls_rustcrypto::provider());
    let client_certs = load_certs(cert_path)?;
    let client_key = load_private_key(key_path)?;
    let ca_certs = load_certs(server_ca_path)?;

    let mut roots = RootCertStore::empty();
    for c in ca_certs {
        roots
            .add(c)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("server CA: {e}")))?;
    }

    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| io::Error::other(format!("TLS 1.3 config: {e}")))?
        .with_root_certificates(roots)
        .with_client_auth_cert(client_certs, client_key)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("client cert/key: {e}")))?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}
