//! Hardware- and async-agnostic wire protocol types for Phase 2 remote control.
//!
//! Kept free of `tokio`, `axum`, `rustls`, `serde`, and `serde_json` so future
//! constrained controllers (e.g., ESP32 firmware) can reuse the exact same
//! DDP framing, AEAD envelope constants, validation rules, and timing math.

use std::fmt;

/// Default UDP port for DDP pixel streaming.
pub const DEFAULT_DDP_PORT: u16 = 4048;

/// Default HTTPS/HTTP control plane port.
pub const DEFAULT_HTTP_PORT: u16 = 8443;

/// Default internal Prometheus `/metrics` scrape port (avoids `node_exporter` on `:9100`).
pub const DEFAULT_METRICS_PORT: u16 = 9108;

/// Default bounded frame queue depth (`~60 ms` jitter cushion @ `50 Hz`).
pub const DEFAULT_BUFFER_DEPTH: usize = 3;

/// Default max concurrent SSE telemetry clients.
pub const DEFAULT_MAX_SSE_CLIENTS: usize = 2;

/// Default in-memory playlist budget (`512 MiB`).
pub const DEFAULT_MAX_PLAYLIST_BYTES: usize = 512 * 1024 * 1024;

/// Default idle watchdog timeout in seconds (streaming mode only).
pub const DEFAULT_IDLE_TIMEOUT_SECS: f64 = 5.0;

/// Default hold period before blanking when `idle_action = "hold-then-blank"`.
pub const DEFAULT_IDLE_HOLD_SECS: f64 = 10.0;

/// Default writer session lease TTL in seconds.
pub const DEFAULT_LEASE_TTL_SECS: f64 = 30.0;

/// Default stream stall teardown timeout in seconds (`0` disables teardown).
pub const DEFAULT_STREAM_STALL_TIMEOUT_SECS: f64 = 30.0;

/// Standard DDP header size in bytes.
pub const DDP_HEADER_LEN: usize = 10;

/// DDP v1 version flag byte (`0b0100_0000`).
pub const DDP_VER1: u8 = 0x40;

/// DDP `PUSH` flag (last packet of a frame; latch on receipt).
pub const DDP_PUSH: u8 = 0x01;

/// DDP RGB pixel data type (`0b0000_1011`: RGB, 8-bit/channel).
pub const DDP_TYPE_RGB24: u8 = 0x0B;

/// Default DDP output ID (`1` = default display device).
pub const DDP_ID_DISPLAY: u8 = 1;

/// Maximum RGB24 payload per plain DDP packet (`480` RGB pixels).
pub const MAX_PLAIN_DDP_PAYLOAD: usize = 1440;

/// Maximum RGB24 payload per AEAD-encapsulated DDP packet (stays under `1,500 B` Ethernet MTU).
pub const MAX_AEAD_DDP_PAYLOAD: usize = 1396;

/// L4 AEAD envelope magic bytes (`0xDF` is outside standard DDP byte-0 range `0x40..=0x7F`).
pub const AEAD_MAGIC: [u8; 4] = [0xDF, 0x52, 0x44, 0x01];

/// Cleartext outer header size (`4B magic + 4B session_tag + 8B pkt_counter`), also used as AAD.
pub const AEAD_OUTER_HEADER_LEN: usize = 16;

/// Encrypted inner framing header size (`1B inner_type + 1B frame_seq + 1B shard_idx + 1B k:m`).
pub const AEAD_INNER_HEADER_LEN: usize = 4;

/// Poly1305 authentication tag size in bytes.
pub const AEAD_TAG_LEN: usize = 16;

/// Nonce prefix size in bytes (`4B nonce_prefix || 8B pkt_counter = 12B nonce`).
pub const AEAD_NONCE_PREFIX_LEN: usize = 4;

/// AEAD key size in bytes (`ChaCha20-Poly1305` = 256-bit key).
pub const AEAD_KEY_LEN: usize = 32;

/// Inner framing type for v2 raw DDP packet inside AEAD envelope.
pub const INNER_TYPE_DDP: u8 = 0x01;

/// Reserved inner framing type for v3 RS(k, m) data shard.
pub const INNER_TYPE_RS_DATA: u8 = 0x02;

/// Reserved inner framing type for v3 RS(k, m) parity shard.
pub const INNER_TYPE_RS_PARITY: u8 = 0x03;

/// Supported wire pixel formats. Phase 2 standardizes on `RGB24` for xLights/WLED interop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PixelFormat {
    #[default]
    Rgb24,
}

impl PixelFormat {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "rgb24" | "rgb" => Ok(Self::Rgb24),
            other => Err(format!(
                "invalid pixel_format '{other}' (expected: rgb24)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rgb24 => "rgb24",
        }
    }

    #[inline]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgb24 => 3,
        }
    }
}

impl fmt::Display for PixelFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// UDP packet loss handling policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LossPolicy {
    /// Write received chunks at offset and latch on `PUSH` (default; avoids stalls).
    #[default]
    ApplyPartial,
    /// Require full `0..expected_bytes` coverage per frame; drop partial frames (zero tearing).
    DropIncomplete,
}

impl LossPolicy {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "apply-partial" | "apply_partial" | "partial" => Ok(Self::ApplyPartial),
            "drop-incomplete" | "drop_incomplete" | "drop" => Ok(Self::DropIncomplete),
            other => Err(format!(
                "invalid loss_policy '{other}' (expected: apply-partial | drop-incomplete)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApplyPartial => "apply-partial",
            Self::DropIncomplete => "drop-incomplete",
        }
    }
}

impl fmt::Display for LossPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Action taken when live UDP streaming hits `idle_timeout_secs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IdleAction {
    /// Actively transmit and latch `Rgb::BLACK` immediately on timeout.
    #[default]
    Blank,
    /// Hold the last rendered frame for `idle_hold_secs`, then actively blank.
    HoldThenBlank,
}

impl IdleAction {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "blank" => Ok(Self::Blank),
            "hold-then-blank" | "hold_then_blank" => Ok(Self::HoldThenBlank),
            other => Err(format!(
                "invalid idle_action '{other}' (expected: blank | hold-then-blank)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blank => "blank",
            Self::HoldThenBlank => "hold-then-blank",
        }
    }
}

impl fmt::Display for IdleAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Control/SSE plane transport security mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControlSecurity {
    /// Mutual TLS 1.3 (pure-Rust `rustls` + `rustls-rustcrypto`).
    #[default]
    Mtls,
    /// Unencrypted HTTP (opt-in only for isolated VLANs / bench / constrained MCUs).
    Plain,
}

impl ControlSecurity {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "mtls" | "tls" => Ok(Self::Mtls),
            "plain" | "http" | "none" => Ok(Self::Plain),
            other => Err(format!(
                "invalid control_security '{other}' (expected: mtls | plain)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mtls => "mtls",
            Self::Plain => "plain",
        }
    }
}

impl fmt::Display for ControlSecurity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// DDP UDP data plane security mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DdpSecurity {
    /// L4 `ChaCha20-Poly1305` authenticated & encrypted envelope bootstrapped over session API.
    #[default]
    Aead,
    /// Standard unencrypted DDP (compatible with xLights/WLED/FPP).
    Plain,
}

impl DdpSecurity {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "aead" | "chacha20-poly1305" => Ok(Self::Aead),
            "plain" | "none" => Ok(Self::Plain),
            other => Err(format!(
                "invalid ddp_security '{other}' (expected: aead | plain)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aead => "aead",
            Self::Plain => "plain",
        }
    }
}

impl fmt::Display for DdpSecurity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validates that the control plane is at least as protected as the data plane.
/// Rejects `control_security = "plain"` paired with `ddp_security = "aead"`.
pub fn validate_security_pair(
    control: ControlSecurity,
    ddp: DdpSecurity,
) -> Result<(), String> {
    if control == ControlSecurity::Plain && ddp == DdpSecurity::Aead {
        return Err(
            "illegal security combination: control_security=\"plain\" cannot be paired with ddp_security=\"aead\" (session key would cross unencrypted HTTP)"
                .into(),
        );
    }
    Ok(())
}

/// Controller operating mode reported in `/api/v1/state` and telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControllerMode {
    /// Fail-safe interlock active; no physical output writes are performed.
    Maintenance,
    /// Idle and ready for streaming, playback, or self-test.
    #[default]
    Idle,
    /// Live UDP streaming active.
    Streaming,
    /// Running a built-in pattern or stored sequence self-test.
    SelfTest,
    /// Running autonomous playlist or raw-clip playback.
    Playback,
}

impl ControllerMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Maintenance => "maintenance",
            Self::Idle => "idle",
            Self::Streaming => "streaming",
            Self::SelfTest => "self-test",
            Self::Playback => "playback",
        }
    }
}

impl fmt::Display for ControllerMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Stream health status emitted over SSE `/api/v1/telemetry`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HealthStatus {
    #[default]
    Ok,
    SlowDown,
    Underrun,
    LossDetected,
    Maintenance,
}

impl HealthStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::SlowDown => "slow_down",
            Self::Underrun => "underrun",
            Self::LossDetected => "loss_detected",
            Self::Maintenance => "maintenance",
        }
    }
}

/// Negotiated 10-byte standard DDP v1 packet header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DdpHeader {
    pub flags: u8,
    /// 4-bit rolling sequence counter (`1..=15`, `0` = unused).
    pub seq: u8,
    pub data_type: u8,
    pub id: u8,
    /// Byte offset into the logical frame buffer.
    pub offset: u32,
    /// Payload length in bytes.
    pub length: u16,
}

impl DdpHeader {
    pub fn new(seq: u8, offset: u32, length: u16, push: bool) -> Self {
        let mut flags = DDP_VER1;
        if push {
            flags |= DDP_PUSH;
        }
        Self {
            flags,
            seq: seq & 0x0F,
            data_type: DDP_TYPE_RGB24,
            id: DDP_ID_DISPLAY,
            offset,
            length,
        }
    }

    #[inline]
    pub fn is_push(&self) -> bool {
        (self.flags & DDP_PUSH) != 0
    }

    #[inline]
    pub fn is_ddp_v1(first_byte: u8) -> bool {
        (first_byte & 0xC0) == DDP_VER1
    }

    pub fn encode(&self) -> [u8; DDP_HEADER_LEN] {
        let off = self.offset.to_be_bytes();
        let len = self.length.to_be_bytes();
        [
            self.flags,
            self.seq & 0x0F,
            self.data_type,
            self.id,
            off[0],
            off[1],
            off[2],
            off[3],
            len[0],
            len[1],
        ]
    }

    pub fn decode(buf: &[u8]) -> Result<Self, &'static str> {
        if buf.len() < DDP_HEADER_LEN {
            return Err("DDP packet shorter than 10-byte header");
        }
        let flags = buf[0];
        if !Self::is_ddp_v1(flags) {
            return Err("invalid DDP version bits");
        }
        let seq = buf[1] & 0x0F;
        let data_type = buf[2];
        let id = buf[3];
        let offset = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
        let length = u16::from_be_bytes([buf[8], buf[9]]);
        if buf.len() < DDP_HEADER_LEN + length as usize {
            return Err("DDP packet payload truncated");
        }
        Ok(Self {
            flags,
            seq,
            data_type,
            id,
            offset,
            length,
        })
    }
}

/// Cleartext 16-byte AEAD outer envelope header (also passed verbatim as Poly1305 AAD).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AeadOuterHeader {
    pub session_tag: [u8; 4],
    pub pkt_counter: u64,
}

impl AeadOuterHeader {
    #[inline]
    pub fn has_magic(buf: &[u8]) -> bool {
        buf.len() >= AEAD_MAGIC.len() && buf[..4] == AEAD_MAGIC
    }

    pub fn encode(&self) -> [u8; AEAD_OUTER_HEADER_LEN] {
        let ctr = self.pkt_counter.to_be_bytes();
        [
            AEAD_MAGIC[0],
            AEAD_MAGIC[1],
            AEAD_MAGIC[2],
            AEAD_MAGIC[3],
            self.session_tag[0],
            self.session_tag[1],
            self.session_tag[2],
            self.session_tag[3],
            ctr[0],
            ctr[1],
            ctr[2],
            ctr[3],
            ctr[4],
            ctr[5],
            ctr[6],
            ctr[7],
        ]
    }

    pub fn decode(buf: &[u8]) -> Result<Self, &'static str> {
        if buf.len() < AEAD_OUTER_HEADER_LEN {
            return Err("AEAD packet shorter than outer header");
        }
        if buf[..4] != AEAD_MAGIC {
            return Err("invalid AEAD magic");
        }
        let session_tag = [buf[4], buf[5], buf[6], buf[7]];
        let pkt_counter = u64::from_be_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]);
        Ok(Self {
            session_tag,
            pkt_counter,
        })
    }

    #[inline]
    pub fn make_nonce(&self, nonce_prefix: [u8; AEAD_NONCE_PREFIX_LEN]) -> [u8; 12] {
        let ctr = self.pkt_counter.to_be_bytes();
        [
            nonce_prefix[0],
            nonce_prefix[1],
            nonce_prefix[2],
            nonce_prefix[3],
            ctr[0],
            ctr[1],
            ctr[2],
            ctr[3],
            ctr[4],
            ctr[5],
            ctr[6],
            ctr[7],
        ]
    }
}

/// Encrypted 4-byte inner framing header (reserves v3 `RS(k, m)` fields with zero breaking change).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InnerHeader {
    pub inner_type: u8,
    pub frame_seq: u8,
    pub shard_idx: u8,
    pub k: u8,
    pub m: u8,
}

impl InnerHeader {
    pub const fn raw_ddp(frame_seq: u8) -> Self {
        Self {
            inner_type: INNER_TYPE_DDP,
            frame_seq,
            shard_idx: 0,
            k: 0,
            m: 0,
        }
    }

    pub fn encode(&self) -> [u8; AEAD_INNER_HEADER_LEN] {
        [
            self.inner_type,
            self.frame_seq,
            self.shard_idx,
            ((self.k & 0x0F) << 4) | (self.m & 0x0F),
        ]
    }

    pub fn decode(buf: &[u8]) -> Result<Self, &'static str> {
        if buf.len() < AEAD_INNER_HEADER_LEN {
            return Err("inner framing header truncated");
        }
        Ok(Self {
            inner_type: buf[0],
            frame_seq: buf[1],
            shard_idx: buf[2],
            k: (buf[3] >> 4) & 0x0F,
            m: buf[3] & 0x0F,
        })
    }
}

/// 64-bit sliding replay window for AEAD packet counters.
///
/// Split into `check()` (read-only, called before Poly1305 verification) and
/// `accept()` (called **only after** tag verification succeeds) so a forged
/// packet with a huge `pkt_counter` can never advance the window and lock out
/// the legitimate client.
#[derive(Clone, Debug, Default)]
pub struct ReplayWindow {
    highest: u64,
    bitmap: u64,
    initialized: bool,
}

impl ReplayWindow {
    pub const fn new() -> Self {
        Self {
            highest: 0,
            bitmap: 0,
            initialized: false,
        }
    }

    /// Read-only replay check. Returns `true` if `counter` is fresh/acceptable.
    pub fn check(&self, counter: u64) -> bool {
        if !self.initialized {
            return true;
        }
        if counter > self.highest {
            return true;
        }
        let delta = self.highest - counter;
        if delta >= 64 {
            return false;
        }
        (self.bitmap & (1u64 << delta)) == 0
    }

    /// Records `counter` as seen **after** AEAD authentication passes.
    pub fn accept(&mut self, counter: u64) {
        if !self.initialized {
            self.highest = counter;
            self.bitmap = 1;
            self.initialized = true;
            return;
        }
        if counter > self.highest {
            let shift = counter - self.highest;
            if shift >= 64 {
                self.bitmap = 1;
            } else {
                self.bitmap = (self.bitmap << shift) | 1;
            }
            self.highest = counter;
        } else {
            let delta = self.highest - counter;
            if delta < 64 {
                self.bitmap |= 1u64 << delta;
            }
        }
    }

    pub fn reset(&mut self) {
        self.highest = 0;
        self.bitmap = 0;
        self.initialized = false;
    }
}

/// Computes worst-case wire transmission time in microseconds for a single WS28xx channel
/// plus the latch reset pulse.
///
/// Formula: `((max_channel_leds * 24 + reset_bytes) * 8 * 1_000_000) / spi_hz`.
pub fn compute_wire_time_us(max_channel_leds: usize, reset_bytes: usize, spi_hz: u32) -> u64 {
    if spi_hz == 0 {
        return 0;
    }
    let total_bits = ((max_channel_leds as u128) * 24 + (reset_bytes as u128)) * 8;
    ((total_bits * 1_000_000) / (spi_hz as u128)) as u64
}

/// Computes maximum achievable refresh rate (Hz) given wire time and a small safety margin.
///
/// Uses a `95%` duty cap when `wire_time_us > 0`, clamped to `[1, 120]`.
pub fn compute_max_fps(wire_time_us: u64) -> u64 {
    if wire_time_us == 0 {
        return 120;
    }
    let fps = (1_000_000u64.saturating_mul(95)) / (wire_time_us.saturating_mul(100));
    fps.clamp(1, 120)
}

/// Active negotiable session configuration (`PUT /api/v1/config`).
#[derive(Clone, Debug, PartialEq)]
pub struct SessionConfig {
    pub target_fps: u64,
    pub brightness: u8,
    pub buffer_depth: usize,
    pub loss_policy: LossPolicy,
    pub pixel_format: PixelFormat,
    pub idle_timeout_secs: f64,
    pub idle_action: IdleAction,
    pub idle_hold_secs: f64,
}

impl SessionConfig {
    pub fn default_with_limits(
        target_fps: u64,
        max_brightness: u8,
        buffer_depth: usize,
        loss_policy: LossPolicy,
        idle_timeout_secs: f64,
        idle_action: IdleAction,
        idle_hold_secs: f64,
    ) -> Self {
        Self {
            target_fps,
            brightness: max_brightness,
            buffer_depth: buffer_depth.max(1),
            loss_policy,
            pixel_format: PixelFormat::Rgb24,
            idle_timeout_secs,
            idle_action,
            idle_hold_secs,
        }
    }

    /// Validates requested session parameters against read-only controller hardware caps.
    /// Returns a list of `(field, message)` pairs so HTTP handlers can emit structured `422` errors.
    pub fn validate(&self, max_fps: u64, max_brightness: u8) -> Result<(), Vec<(String, String)>> {
        let mut errors = Vec::new();
        if self.target_fps == 0 || self.target_fps > max_fps {
            errors.push((
                "target_fps".into(),
                format!("must be in 1..={max_fps} (requested {})", self.target_fps),
            ));
        }
        if self.brightness > max_brightness {
            errors.push((
                "brightness".into(),
                format!(
                    "exceeds controller safety cap max_brightness={max_brightness} (requested {})",
                    self.brightness
                ),
            ));
        }
        if self.buffer_depth == 0 || self.buffer_depth > 32 {
            errors.push((
                "buffer_depth".into(),
                format!("must be in 1..=32 (requested {})", self.buffer_depth),
            ));
        }
        if !self.idle_timeout_secs.is_finite() || self.idle_timeout_secs < 0.0 {
            errors.push((
                "idle_timeout_secs".into(),
                "must be a finite non-negative number".into(),
            ));
        }
        if !self.idle_hold_secs.is_finite() || self.idle_hold_secs < 0.0 {
            errors.push((
                "idle_hold_secs".into(),
                "must be a finite non-negative number".into(),
            ));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Returns `true` if changing from `self` to `other` requires resetting `FrameQueue` and `frame_seq`.
    pub fn requires_queue_reset(&self, other: &SessionConfig) -> bool {
        self.target_fps != other.target_fps
            || self.buffer_depth != other.buffer_depth
            || self.pixel_format != other.pixel_format
    }
}

/// Snapshot of client-facing stream health & backpressure metrics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TelemetrySnapshot {
    pub status: HealthStatus,
    pub mode: ControllerMode,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddp_header_round_trip() {
        let hdr = DdpHeader::new(7, 2880, 1440, true);
        let bytes = hdr.encode();
        assert_eq!(bytes.len(), DDP_HEADER_LEN);
        assert!(DdpHeader::is_ddp_v1(bytes[0]));
        assert!(hdr.is_push());

        let mut pkt = bytes.to_vec();
        pkt.extend(vec![0xAA; 1440]);
        let decoded = DdpHeader::decode(&pkt).unwrap();
        assert_eq!(decoded, hdr);
    }

    #[test]
    fn aead_magic_does_not_collide_with_ddp() {
        assert!(!DdpHeader::is_ddp_v1(AEAD_MAGIC[0]));
        let outer = AeadOuterHeader {
            session_tag: [1, 2, 3, 4],
            pkt_counter: 0x0102_0304_0506_0708,
        };
        let encoded = outer.encode();
        assert!(AeadOuterHeader::has_magic(&encoded));
        assert_eq!(AeadOuterHeader::decode(&encoded).unwrap(), outer);
        let nonce = outer.make_nonce([0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(&nonce[..4], &[0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(&nonce[4..], &outer.pkt_counter.to_be_bytes());
    }

    #[test]
    fn inner_header_round_trip() {
        let ih = InnerHeader {
            inner_type: INNER_TYPE_RS_DATA,
            frame_seq: 42,
            shard_idx: 3,
            k: 5,
            m: 2,
        };
        let enc = ih.encode();
        assert_eq!(InnerHeader::decode(&enc).unwrap(), ih);
    }

    #[test]
    fn replay_window_check_and_accept_are_separated() {
        let mut rw = ReplayWindow::new();
        assert!(rw.check(10));
        // Calling check alone must NOT advance the window.
        assert!(rw.check(10));
        assert!(rw.check(1000));
        rw.accept(10);
        assert!(!rw.check(10));
        assert!(rw.check(11));
        rw.accept(12);
        assert!(rw.check(11));
        rw.accept(11);
        assert!(!rw.check(11));
        // Too old once window advances by >= 64
        rw.accept(80);
        assert!(!rw.check(10));
        assert!(rw.check(17));
        assert!(!rw.check(16));
    }

    #[test]
    fn wire_time_and_max_fps_match_rpi5_budget() {
        // 500 LEDs * 24 + 250 reset = 12,250 bytes = 98,000 bits @ 6.4 MHz = 15,312.5 us
        let wire_us = compute_wire_time_us(500, 250, 6_400_000);
        assert_eq!(wire_us, 15_312);
        let max_fps = compute_max_fps(wire_us);
        assert_eq!(max_fps, 62);

        // 144 LEDs: 144 * 24 + 250 = 3,706 bytes = 29,648 bits @ 6.4 MHz = 4,632.5 us
        let bench_us = compute_wire_time_us(144, 250, 6_400_000);
        assert_eq!(bench_us, 4_632);
        assert_eq!(compute_max_fps(bench_us), 120);
    }

    #[test]
    fn session_config_validation_and_security_pair() {
        assert!(validate_security_pair(ControlSecurity::Mtls, DdpSecurity::Aead).is_ok());
        assert!(validate_security_pair(ControlSecurity::Mtls, DdpSecurity::Plain).is_ok());
        assert!(validate_security_pair(ControlSecurity::Plain, DdpSecurity::Plain).is_ok());
        assert!(validate_security_pair(ControlSecurity::Plain, DdpSecurity::Aead).is_err());

        let mut cfg = SessionConfig::default_with_limits(
            50,
            48,
            3,
            LossPolicy::ApplyPartial,
            5.0,
            IdleAction::Blank,
            10.0,
        );
        assert!(cfg.validate(62, 48).is_ok());
        cfg.target_fps = 100;
        cfg.brightness = 200;
        cfg.buffer_depth = 0;
        let errs = cfg.validate(62, 48).unwrap_err();
        assert_eq!(errs.len(), 3);
    }
}