//! Unified `TelemetryHub` and `tracing` logging setup.
//!
//! Feeds three outputs from one atomic counter store:
//! 1. Client SSE (`GET /api/v1/telemetry`) — stream health & backpressure ONLY (no auth failures).
//! 2. Snapshot on `GET /api/v1/state`.
//! 3. Prometheus exposition (`GET /metrics` on internal port) — includes security counters & histogram.

use crate::protocol::{ControllerMode, HealthStatus, TelemetrySnapshot};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Instant;
use tokio::sync::broadcast;
use tracing_subscriber::fmt::MakeWriter;

static TRACING_INIT: Once = Once::new();

/// Duration (ms) a stream-health alert stays active after the most recent event (prevents flapping).
const ALERT_HOLD_MS: u64 = 1_500;

/// Histogram upper bounds (microseconds) for `rustyled_render_time_us`.
const HIST_BUCKETS_US: [u64; 8] = [500, 1_000, 2_000, 5_000, 10_000, 15_000, 20_000, 50_000];

/// Clones log writes to both `stderr` and an optional append-mode log file.
#[derive(Clone)]
struct TeeMakeWriter {
    file: Option<Arc<Mutex<File>>>,
}

struct TeeWriter {
    file: Option<Arc<Mutex<File>>>,
}

impl<'a> MakeWriter<'a> for TeeMakeWriter {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter {
            file: self.file.clone(),
        }
    }
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(buf);
        if let Some(ref f) = self.file {
            if let Ok(mut guard) = f.lock() {
                let _ = guard.write_all(buf);
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        if let Some(ref f) = self.file {
            if let Ok(mut guard) = f.lock() {
                let _ = guard.flush();
            }
        }
        Ok(())
    }
}

/// Initializes the global `tracing` subscriber (`text` or `json` format) with timestamps,
/// writing to `stderr` and optionally teeing to `log_file`. Safe to call once or repeatedly.
pub fn init_tracing(level: &str, format: &str, log_file: Option<&Path>) {
    let level = level.to_owned();
    let format = format.to_owned();
    let log_file = log_file.map(Path::to_path_buf);
    TRACING_INIT.call_once(move || {
        let file = log_file.and_then(|path| {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            match OpenOptions::new().create(true).append(true).open(&path) {
                Ok(f) => Some(Arc::new(Mutex::new(f))),
                Err(e) => {
                    eprintln!("warning: failed to open log file '{}': {e}", path.display());
                    None
                }
            }
        });

        let has_file = file.is_some();
        let writer = TeeMakeWriter { file };
        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));
        if format.eq_ignore_ascii_case("json") {
            let _ = tracing_subscriber::fmt()
                .json()
                .with_env_filter(filter)
                .with_writer(writer)
                .try_init();
        } else {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(!has_file)
                .with_writer(writer)
                .try_init();
        }
    });
}

/// Thread-safe telemetry hub shared across the DDP receiver, render loop, REST API, SSE, and `/metrics`.
pub struct TelemetryHub {
    created_at: Instant,
    mode: AtomicU8,
    output_enabled: AtomicBool,
    rx_packets: AtomicU64,
    rx_bytes: AtomicU64,
    rx_frames: AtomicU64,
    rendered_frames: AtomicU64,
    gated_frames: AtomicU64,
    dropped_overrun: AtomicU64,
    dropped_incomplete: AtomicU64,
    partial_frames: AtomicU64,
    seq_gaps: AtomicU64,
    ooo_packets: AtomicU64,
    underruns: AtomicU64,
    /// Monotonic `elapsed_ms + 1` timestamps of the most recent health events (`0` = never).
    last_overrun_ms: AtomicU64,
    last_loss_ms: AtomicU64,
    last_underrun_ms: AtomicU64,
    queue_depth: AtomicUsize,
    buffer_capacity: AtomicUsize,
    measured_fps_x100: AtomicU64,
    render_time_us: AtomicU64,
    max_fps: AtomicU64,
    wire_time_us: AtomicU64,
    active_brightness: AtomicU8,

    // Operator / security metrics (NEVER emitted to client-facing SSE)
    rejected_auth_packets: AtomicU64,
    rejected_auth_bytes: AtomicU64,
    stream_stall_teardowns: AtomicU64,
    active_session_present: AtomicBool,
    active_session_client: Mutex<String>,

    // Render time histogram buckets (cumulative counts computed on export)
    render_buckets: [AtomicU64; 9], // 8 finite + +Inf
    render_time_sum_us: AtomicU64,
    render_time_count: AtomicU64,

    // Active SSE subscriber count for max_sse_clients cap
    sse_clients: AtomicUsize,

    // Broadcast channel for immediate SSE alerts (overrun / loss / underrun / mode change)
    alert_tx: broadcast::Sender<TelemetrySnapshot>,
}

impl TelemetryHub {
    pub fn new(
        initial_mode: ControllerMode,
        output_enabled: bool,
        buffer_capacity: usize,
        max_fps: u64,
        wire_time_us: u64,
        active_brightness: u8,
    ) -> Self {
        let (alert_tx, _) = broadcast::channel(32);
        Self {
            created_at: Instant::now(),
            mode: AtomicU8::new(mode_to_u8(initial_mode)),
            output_enabled: AtomicBool::new(output_enabled),
            rx_packets: AtomicU64::new(0),
            rx_bytes: AtomicU64::new(0),
            rx_frames: AtomicU64::new(0),
            rendered_frames: AtomicU64::new(0),
            gated_frames: AtomicU64::new(0),
            dropped_overrun: AtomicU64::new(0),
            dropped_incomplete: AtomicU64::new(0),
            partial_frames: AtomicU64::new(0),
            seq_gaps: AtomicU64::new(0),
            ooo_packets: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            last_overrun_ms: AtomicU64::new(0),
            last_loss_ms: AtomicU64::new(0),
            last_underrun_ms: AtomicU64::new(0),
            queue_depth: AtomicUsize::new(0),
            buffer_capacity: AtomicUsize::new(buffer_capacity),
            measured_fps_x100: AtomicU64::new(0),
            render_time_us: AtomicU64::new(0),
            max_fps: AtomicU64::new(max_fps),
            wire_time_us: AtomicU64::new(wire_time_us),
            active_brightness: AtomicU8::new(active_brightness),
            rejected_auth_packets: AtomicU64::new(0),
            rejected_auth_bytes: AtomicU64::new(0),
            stream_stall_teardowns: AtomicU64::new(0),
            active_session_present: AtomicBool::new(false),
            active_session_client: Mutex::new(String::new()),
            render_buckets: Default::default(),
            render_time_sum_us: AtomicU64::new(0),
            render_time_count: AtomicU64::new(0),
            sse_clients: AtomicUsize::new(0),
            alert_tx,
        }
    }

    pub fn subscribe_alerts(&self) -> broadcast::Receiver<TelemetrySnapshot> {
        self.alert_tx.subscribe()
    }

    pub fn try_acquire_sse_slot(&self, max_clients: usize) -> bool {
        let mut cur = self.sse_clients.load(Ordering::Relaxed);
        loop {
            if cur >= max_clients {
                return false;
            }
            match self.sse_clients.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(next) => cur = next,
            }
        }
    }

    pub fn release_sse_slot(&self) {
        self.sse_clients.fetch_sub(1, Ordering::AcqRel);
    }

    pub fn emit_alert(&self) {
        if self.alert_tx.receiver_count() > 0 {
            let _ = self.alert_tx.send(self.snapshot());
        }
    }

    pub fn set_mode(&self, mode: ControllerMode, output_enabled: bool) {
        self.mode.store(mode_to_u8(mode), Ordering::Relaxed);
        self.output_enabled.store(output_enabled, Ordering::Relaxed);
        self.emit_alert();
    }

    pub fn set_brightness(&self, brightness: u8) {
        self.active_brightness.store(brightness, Ordering::Relaxed);
    }

    pub fn set_queue_stats(&self, depth: usize, capacity: usize) {
        self.queue_depth.store(depth, Ordering::Relaxed);
        self.buffer_capacity.store(capacity, Ordering::Relaxed);
    }

    pub fn set_measured_fps(&self, fps: f64) {
        let scaled = (fps.max(0.0) * 100.0).round() as u64;
        self.measured_fps_x100.store(scaled, Ordering::Relaxed);
    }

    pub fn set_active_session(&self, client_name: Option<&str>) {
        if let Some(name) = client_name {
            *self.active_session_client.lock().unwrap() = name.to_owned();
            self.active_session_present.store(true, Ordering::Relaxed);
        } else {
            self.active_session_present.store(false, Ordering::Relaxed);
            self.active_session_client.lock().unwrap().clear();
        }
    }

    pub fn record_rx_packet(&self, bytes: u64) {
        self.rx_packets.fetch_add(1, Ordering::Relaxed);
        self.rx_bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn rx_packets(&self) -> u64 {
        self.rx_packets.load(Ordering::Relaxed)
    }

    pub fn record_rx_frame(&self) {
        self.rx_frames.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_rendered_frame(&self, render_us: u64) {
        self.rendered_frames.fetch_add(1, Ordering::Relaxed);
        self.render_time_us.store(render_us, Ordering::Relaxed);
        self.render_time_sum_us.fetch_add(render_us, Ordering::Relaxed);
        self.render_time_count.fetch_add(1, Ordering::Relaxed);
        let mut placed = false;
        for (idx, &bound) in HIST_BUCKETS_US.iter().enumerate() {
            if render_us <= bound {
                self.render_buckets[idx].fetch_add(1, Ordering::Relaxed);
                placed = true;
                break;
            }
        }
        if !placed {
            self.render_buckets[HIST_BUCKETS_US.len()].fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn record_gated_frame(&self) {
        self.gated_frames.fetch_add(1, Ordering::Relaxed);
    }

    fn now_ms_tag(&self) -> u64 {
        (self.created_at.elapsed().as_millis() as u64).saturating_add(1)
    }

    fn is_recent(&self, tag: &AtomicU64, now_tag: u64) -> bool {
        let last = tag.load(Ordering::Relaxed);
        last != 0 && now_tag.saturating_sub(last) <= ALERT_HOLD_MS
    }

    pub fn record_overrun(&self) {
        self.dropped_overrun.fetch_add(1, Ordering::Relaxed);
        self.last_overrun_ms.store(self.now_ms_tag(), Ordering::Relaxed);
        self.emit_alert();
    }

    pub fn record_dropped_incomplete(&self) {
        self.dropped_incomplete.fetch_add(1, Ordering::Relaxed);
        self.last_loss_ms.store(self.now_ms_tag(), Ordering::Relaxed);
        self.emit_alert();
    }

    pub fn record_partial_frame(&self) {
        self.partial_frames.fetch_add(1, Ordering::Relaxed);
        self.emit_alert();
    }

    pub fn record_seq_gap(&self) {
        self.seq_gaps.fetch_add(1, Ordering::Relaxed);
        self.last_loss_ms.store(self.now_ms_tag(), Ordering::Relaxed);
        self.emit_alert();
    }

    pub fn record_ooo_packet(&self) {
        self.ooo_packets.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_underrun(&self) {
        self.underruns.fetch_add(1, Ordering::Relaxed);
        self.last_underrun_ms.store(self.now_ms_tag(), Ordering::Relaxed);
        self.emit_alert();
    }

    pub fn record_rejected_auth(&self, bytes: u64) {
        self.rejected_auth_packets.fetch_add(1, Ordering::Relaxed);
        self.rejected_auth_bytes.fetch_add(bytes, Ordering::Relaxed);
        // Intentionally does NOT emit to client SSE.
    }

    pub fn record_stream_stall_teardown(&self) {
        self.stream_stall_teardowns.fetch_add(1, Ordering::Relaxed);
    }

    pub fn mode(&self) -> ControllerMode {
        u8_to_mode(self.mode.load(Ordering::Relaxed))
    }

    pub fn output_enabled(&self) -> bool {
        self.output_enabled.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        let mode = self.mode();
        let output_enabled = self.output_enabled();
        let dropped_overrun = self.dropped_overrun.load(Ordering::Relaxed);
        let dropped_incomplete = self.dropped_incomplete.load(Ordering::Relaxed);
        let seq_gaps = self.seq_gaps.load(Ordering::Relaxed);
        let underruns = self.underruns.load(Ordering::Relaxed);
        let queue_depth = self.queue_depth.load(Ordering::Relaxed);
        let buffer_capacity = self.buffer_capacity.load(Ordering::Relaxed);

        let now_tag = self.now_ms_tag();
        let status = if mode == ControllerMode::Maintenance {
            HealthStatus::Maintenance
        } else if self.is_recent(&self.last_overrun_ms, now_tag) {
            HealthStatus::SlowDown
        } else if self.is_recent(&self.last_loss_ms, now_tag) {
            HealthStatus::LossDetected
        } else if mode == ControllerMode::Streaming
            && self.is_recent(&self.last_underrun_ms, now_tag)
        {
            HealthStatus::Underrun
        } else {
            HealthStatus::Ok
        };

        TelemetrySnapshot {
            status,
            mode,
            output_enabled,
            rx_packets: self.rx_packets.load(Ordering::Relaxed),
            rx_bytes: self.rx_bytes.load(Ordering::Relaxed),
            rx_frames: self.rx_frames.load(Ordering::Relaxed),
            rendered_frames: self.rendered_frames.load(Ordering::Relaxed),
            gated_frames: self.gated_frames.load(Ordering::Relaxed),
            dropped_overrun,
            dropped_incomplete,
            partial_frames: self.partial_frames.load(Ordering::Relaxed),
            seq_gaps,
            ooo_packets: self.ooo_packets.load(Ordering::Relaxed),
            underruns,
            queue_depth,
            buffer_capacity,
            measured_fps: (self.measured_fps_x100.load(Ordering::Relaxed) as f64) / 100.0,
            render_time_us: self.render_time_us.load(Ordering::Relaxed),
            max_fps: self.max_fps.load(Ordering::Relaxed),
            wire_time_us: self.wire_time_us.load(Ordering::Relaxed),
            active_brightness: self.active_brightness.load(Ordering::Relaxed),
        }
    }

    /// Formats metrics in Prometheus text exposition format (`0.0.4`).
    pub fn render_prometheus(&self) -> String {
        let s = self.snapshot();
        let rejected_pkts = self.rejected_auth_packets.load(Ordering::Relaxed);
        let rejected_bytes = self.rejected_auth_bytes.load(Ordering::Relaxed);
        let stall_teardowns = self.stream_stall_teardowns.load(Ordering::Relaxed);
        let has_session = if self.active_session_present.load(Ordering::Relaxed) {
            1
        } else {
            0
        };
        let client_name = self.active_session_client.lock().unwrap().clone();
        let escaped_client = escape_prom_label(&client_name);

        let mut out = String::with_capacity(2048);
        out.push_str("# HELP rustyled_rx_packets_total Accepted DDP UDP packets received.\n");
        out.push_str("# TYPE rustyled_rx_packets_total counter\n");
        out.push_str(&format!("rustyled_rx_packets_total {}\n", s.rx_packets));

        out.push_str("# HELP rustyled_rx_bytes_total Accepted UDP payload bytes received.\n");
        out.push_str("# TYPE rustyled_rx_bytes_total counter\n");
        out.push_str(&format!("rustyled_rx_bytes_total {}\n", s.rx_bytes));

        out.push_str("# HELP rustyled_rx_frames_total Frames completed by DDP assembler.\n");
        out.push_str("# TYPE rustyled_rx_frames_total counter\n");
        out.push_str(&format!("rustyled_rx_frames_total {}\n", s.rx_frames));

        out.push_str("# HELP rustyled_rendered_frames_total Frames rendered to output.\n");
        out.push_str("# TYPE rustyled_rendered_frames_total counter\n");
        out.push_str(&format!("rustyled_rendered_frames_total {}\n", s.rendered_frames));

        out.push_str("# HELP rustyled_gated_frames_total Frames dropped while in maintenance interlock.\n");
        out.push_str("# TYPE rustyled_gated_frames_total counter\n");
        out.push_str(&format!("rustyled_gated_frames_total {}\n", s.gated_frames));

        out.push_str("# HELP rustyled_dropped_overrun_total Frames dropped due to full queue.\n");
        out.push_str("# TYPE rustyled_dropped_overrun_total counter\n");
        out.push_str(&format!("rustyled_dropped_overrun_total {}\n", s.dropped_overrun));

        out.push_str("# HELP rustyled_dropped_incomplete_total Incomplete frames dropped.\n");
        out.push_str("# TYPE rustyled_dropped_incomplete_total counter\n");
        out.push_str(&format!("rustyled_dropped_incomplete_total {}\n", s.dropped_incomplete));

        out.push_str("# HELP rustyled_partial_frames_total Partial frames applied.\n");
        out.push_str("# TYPE rustyled_partial_frames_total counter\n");
        out.push_str(&format!("rustyled_partial_frames_total {}\n", s.partial_frames));

        out.push_str("# HELP rustyled_seq_gaps_total DDP sequence gaps observed.\n");
        out.push_str("# TYPE rustyled_seq_gaps_total counter\n");
        out.push_str(&format!("rustyled_seq_gaps_total {}\n", s.seq_gaps));

        out.push_str("# HELP rustyled_ooo_packets_total Out-of-order DDP packets observed.\n");
        out.push_str("# TYPE rustyled_ooo_packets_total counter\n");
        out.push_str(&format!("rustyled_ooo_packets_total {}\n", s.ooo_packets));

        out.push_str("# HELP rustyled_underruns_total Render ticks with empty stream queue.\n");
        out.push_str("# TYPE rustyled_underruns_total counter\n");
        out.push_str(&format!("rustyled_underruns_total {}\n", s.underruns));

        out.push_str("# HELP rustyled_rejected_auth_packets_total Rejected unauthenticated/replayed UDP packets.\n");
        out.push_str("# TYPE rustyled_rejected_auth_packets_total counter\n");
        out.push_str(&format!("rustyled_rejected_auth_packets_total {rejected_pkts}\n"));

        out.push_str("# HELP rustyled_rejected_auth_bytes_total Rejected UDP payload bytes.\n");
        out.push_str("# TYPE rustyled_rejected_auth_bytes_total counter\n");
        out.push_str(&format!("rustyled_rejected_auth_bytes_total {rejected_bytes}\n"));

        out.push_str("# HELP rustyled_stream_stall_teardowns_total Sessions torn down due to UDP stall.\n");
        out.push_str("# TYPE rustyled_stream_stall_teardowns_total counter\n");
        out.push_str(&format!("rustyled_stream_stall_teardowns_total {stall_teardowns}\n"));

        out.push_str("# HELP rustyled_queue_depth Current queued frame count.\n");
        out.push_str("# TYPE rustyled_queue_depth gauge\n");
        out.push_str(&format!("rustyled_queue_depth {}\n", s.queue_depth));

        out.push_str("# HELP rustyled_buffer_capacity Configured frame queue capacity.\n");
        out.push_str("# TYPE rustyled_buffer_capacity gauge\n");
        out.push_str(&format!("rustyled_buffer_capacity {}\n", s.buffer_capacity));

        out.push_str("# HELP rustyled_measured_fps Measured render FPS.\n");
        out.push_str("# TYPE rustyled_measured_fps gauge\n");
        out.push_str(&format!("rustyled_measured_fps {:.2}\n", s.measured_fps));

        out.push_str("# HELP rustyled_max_fps Read-only controller max FPS.\n");
        out.push_str("# TYPE rustyled_max_fps gauge\n");
        out.push_str(&format!("rustyled_max_fps {}\n", s.max_fps));

        out.push_str("# HELP rustyled_wire_time_us Estimated wire time per frame in microseconds.\n");
        out.push_str("# TYPE rustyled_wire_time_us gauge\n");
        out.push_str(&format!("rustyled_wire_time_us {}\n", s.wire_time_us));

        out.push_str("# HELP rustyled_active_brightness Active brightness (0..=255).\n");
        out.push_str("# TYPE rustyled_active_brightness gauge\n");
        out.push_str(&format!("rustyled_active_brightness {}\n", s.active_brightness));

        out.push_str("# HELP rustyled_output_enabled 1 when physical outputs are enabled, 0 in maintenance.\n");
        out.push_str("# TYPE rustyled_output_enabled gauge\n");
        out.push_str(&format!(
            "rustyled_output_enabled {}\n",
            if s.output_enabled { 1 } else { 0 }
        ));

        out.push_str("# HELP rustyled_active_session_info Active writer session indicator.\n");
        out.push_str("# TYPE rustyled_active_session_info gauge\n");
        out.push_str(&format!(
            "rustyled_active_session_info{{client_name=\"{escaped_client}\"}} {has_session}\n"
        ));

        out.push_str("# HELP rustyled_render_time_us Render duration histogram in microseconds.\n");
        out.push_str("# TYPE rustyled_render_time_us histogram\n");
        let mut cumulative = 0u64;
        for (idx, &bound) in HIST_BUCKETS_US.iter().enumerate() {
            cumulative += self.render_buckets[idx].load(Ordering::Relaxed);
            out.push_str(&format!(
                "rustyled_render_time_us_bucket{{le=\"{bound}\"}} {cumulative}\n"
            ));
        }
        cumulative += self.render_buckets[HIST_BUCKETS_US.len()].load(Ordering::Relaxed);
        out.push_str(&format!(
            "rustyled_render_time_us_bucket{{le=\"+Inf\"}} {cumulative}\n"
        ));
        out.push_str(&format!(
            "rustyled_render_time_us_sum {}\n",
            self.render_time_sum_us.load(Ordering::Relaxed)
        ));
        out.push_str(&format!(
            "rustyled_render_time_us_count {}\n",
            self.render_time_count.load(Ordering::Relaxed)
        ));

        out
    }
}

fn escape_prom_label(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn mode_to_u8(m: ControllerMode) -> u8 {
    match m {
        ControllerMode::Maintenance => 0,
        ControllerMode::Idle => 1,
        ControllerMode::Streaming => 2,
        ControllerMode::SelfTest => 3,
        ControllerMode::Playback => 4,
    }
}

fn u8_to_mode(v: u8) -> ControllerMode {
    match v {
        0 => ControllerMode::Maintenance,
        1 => ControllerMode::Idle,
        2 => ControllerMode::Streaming,
        3 => ControllerMode::SelfTest,
        _ => ControllerMode::Playback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_status_uses_recent_event_window_without_flapping() {
        let hub = TelemetryHub::new(ControllerMode::Streaming, true, 3, 50, 0, 48);

        // Full queue alone (no overrun) must stay Ok.
        hub.set_queue_stats(3, 3);
        assert_eq!(hub.snapshot().status, HealthStatus::Ok);

        // After an overrun, status stays SlowDown even after queue drains to 2/3.
        hub.record_overrun();
        hub.set_queue_stats(2, 3);
        assert_eq!(hub.snapshot().status, HealthStatus::SlowDown);
    }
}
