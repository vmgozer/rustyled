//! DDP UDP frame reassembly, L4 `ChaCha20-Poly1305` envelope, and async UDP transport.
//!
//! Pipeline order (strictly authenticate before reassembly):
//! - **TX:** standard DDP packet(s) -> inner 4 B header -> AEAD encrypt/tag with outer 16 B AAD.
//! - **RX:** check magic -> read-only replay window `check()` -> Poly1305 verify & decrypt ->
//!   `accept()` replay counter **only after** tag passes -> de-encapsulate -> `DdpAssembler`.

use crate::framebuffer::Rgb;
use crate::protocol::{
    AeadOuterHeader, DdpHeader, DdpSecurity, InnerHeader, LossPolicy, ReplayWindow,
    AEAD_INNER_HEADER_LEN, AEAD_KEY_LEN, AEAD_NONCE_PREFIX_LEN, AEAD_OUTER_HEADER_LEN,
    AEAD_TAG_LEN, DDP_HEADER_LEN, INNER_TYPE_DDP, MAX_AEAD_DDP_PAYLOAD, MAX_PLAIN_DDP_PAYLOAD,
};
use crate::remote::telemetry::TelemetryHub;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::net::UdpSocket;

/// Active session cryptographic context for the AEAD UDP envelope.
#[derive(Clone)]
pub struct AeadSession {
    cipher: ChaCha20Poly1305,
    pub key: [u8; AEAD_KEY_LEN],
    pub nonce_prefix: [u8; AEAD_NONCE_PREFIX_LEN],
    pub session_tag: [u8; 4],
    replay: ReplayWindow,
}

impl AeadSession {
    /// Generates a cryptographically random 256-bit key, 4-byte nonce prefix, and 4-byte session tag.
    pub fn generate() -> io::Result<Self> {
        let mut key = [0u8; AEAD_KEY_LEN];
        let mut nonce_prefix = [0u8; AEAD_NONCE_PREFIX_LEN];
        let mut session_tag = [0u8; 4];
        getrandom::getrandom(&mut key)
            .map_err(|e| io::Error::other(format!("getrandom key failed: {e}")))?;
        getrandom::getrandom(&mut nonce_prefix)
            .map_err(|e| io::Error::other(format!("getrandom nonce_prefix failed: {e}")))?;
        getrandom::getrandom(&mut session_tag)
            .map_err(|e| io::Error::other(format!("getrandom session_tag failed: {e}")))?;
        Ok(Self::from_parts(key, nonce_prefix, session_tag))
    }

    pub fn from_parts(
        key: [u8; AEAD_KEY_LEN],
        nonce_prefix: [u8; AEAD_NONCE_PREFIX_LEN],
        session_tag: [u8; 4],
    ) -> Self {
        let cipher = ChaCha20Poly1305::new((&key).into());
        Self {
            cipher,
            key,
            nonce_prefix,
            session_tag,
            replay: ReplayWindow::new(),
        }
    }

    /// Seals a standard DDP packet inside the v2 L4 AEAD envelope.
    pub fn seal_ddp(&self, pkt_counter: u64, frame_seq: u8, ddp_packet: &[u8]) -> Result<Vec<u8>, &'static str> {
        let outer = AeadOuterHeader {
            session_tag: self.session_tag,
            pkt_counter,
        };
        let outer_bytes = outer.encode();
        let nonce_bytes = outer.make_nonce(self.nonce_prefix);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let inner = InnerHeader::raw_ddp(frame_seq).encode();
        let mut plaintext = Vec::with_capacity(AEAD_INNER_HEADER_LEN + ddp_packet.len());
        plaintext.extend_from_slice(&inner);
        plaintext.extend_from_slice(ddp_packet);

        let ct = self
            .cipher
            .encrypt(
                nonce,
                Payload {
                    msg: &plaintext,
                    aad: &outer_bytes,
                },
            )
            .map_err(|_| "AEAD encrypt failed")?;

        let mut out = Vec::with_capacity(AEAD_OUTER_HEADER_LEN + ct.len());
        out.extend_from_slice(&outer_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Authenticates, decrypts, and replay-checks an incoming AEAD datagram.
    ///
    /// Guarantees:
    /// 1. Full 16-byte outer header is verified via Poly1305 AAD.
    /// 2. Replay window is checked read-only before decrypting.
    /// 3. Replay window is updated **only after** tag verification succeeds.
    pub fn open_ddp(&mut self, datagram: &[u8]) -> Result<(InnerHeader, Vec<u8>), &'static str> {
        if datagram.len() < AEAD_OUTER_HEADER_LEN + AEAD_INNER_HEADER_LEN + AEAD_TAG_LEN {
            return Err("AEAD datagram too short");
        }
        let outer = AeadOuterHeader::decode(datagram)?;
        if outer.session_tag != self.session_tag {
            return Err("AEAD session_tag mismatch");
        }
        if !self.replay.check(outer.pkt_counter) {
            return Err("AEAD replay detected");
        }

        let aad = &datagram[..AEAD_OUTER_HEADER_LEN];
        let ciphertext = &datagram[AEAD_OUTER_HEADER_LEN..];
        let nonce_bytes = outer.make_nonce(self.nonce_prefix);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let plaintext = self
            .cipher
            .decrypt(nonce, Payload { msg: ciphertext, aad })
            .map_err(|_| "AEAD authentication tag invalid")?;

        // Advance replay window ONLY after Poly1305 tag verification succeeds.
        self.replay.accept(outer.pkt_counter);

        let inner = InnerHeader::decode(&plaintext)?;
        if inner.inner_type != INNER_TYPE_DDP {
            return Err("unsupported AEAD inner_type (v3 FEC not yet enabled)");
        }
        Ok((inner, plaintext[AEAD_INNER_HEADER_LEN..].to_vec()))
    }
}

/// Statistics emitted by `DdpAssembler` when processing a DDP packet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AssemblyResult {
    pub completed_frame: bool,
    pub partial_frame: bool,
    pub dropped_incomplete: bool,
    pub seq_gap: bool,
    pub ooo_packet: bool,
}

/// Reassembles fragmented standard DDP `RGB24` packets into complete logical frames.
#[derive(Debug)]
pub struct DdpAssembler {
    expected_bytes: usize,
    loss_policy: LossPolicy,
    staging: Vec<u8>,
    covered: Vec<bool>,
    covered_count: usize,
    current_seq: Option<u8>,
    last_completed_seq: Option<u8>,
    highest_offset: u32,
}

impl DdpAssembler {
    pub fn new(total_pixels: usize, loss_policy: LossPolicy) -> Self {
        let expected_bytes = total_pixels * 3;
        Self {
            expected_bytes,
            loss_policy,
            staging: vec![0u8; expected_bytes],
            covered: vec![false; expected_bytes],
            covered_count: 0,
            current_seq: None,
            last_completed_seq: None,
            highest_offset: 0,
        }
    }

    pub fn set_loss_policy(&mut self, policy: LossPolicy) {
        self.loss_policy = policy;
    }

    /// Resets assembly state and sequence tracking (used on re-entrant `PUT /api/v1/config`).
    pub fn reset(&mut self) {
        self.staging.fill(0);
        self.covered.fill(false);
        self.covered_count = 0;
        self.current_seq = None;
        self.last_completed_seq = None;
        self.highest_offset = 0;
    }

    fn clear_staging(&mut self) {
        self.covered.fill(false);
        self.covered_count = 0;
        self.highest_offset = 0;
    }

    fn is_seq_gap(prev: u8, next: u8) -> bool {
        if prev == 0 || next == 0 {
            return false;
        }
        // 4-bit DDP sequence wraps 1..=15 -> 1
        let expected = if prev == 15 { 1 } else { prev + 1 };
        next != expected
    }

    /// Processes a single decoded standard DDP packet. Returns `(Option<Vec<Rgb>>, AssemblyResult)`.
    pub fn push_packet(&mut self, pkt: &[u8]) -> Result<(Option<Vec<Rgb>>, AssemblyResult), &'static str> {
        let hdr = DdpHeader::decode(pkt)?;
        let payload = &pkt[DDP_HEADER_LEN..DDP_HEADER_LEN + hdr.length as usize];
        let mut res = AssemblyResult::default();

        // Check out-of-order / sequence transitions
        if hdr.seq != 0 {
            match self.current_seq {
                None => {
                    if let Some(prev_done) = self.last_completed_seq {
                        if Self::is_seq_gap(prev_done, hdr.seq) {
                            res.seq_gap = true;
                        }
                    }
                    self.current_seq = Some(hdr.seq);
                }
                Some(cur) if cur != hdr.seq => {
                    // New sequence arrived before previous PUSH: treat previous as incomplete.
                    if self.covered_count > 0 {
                        if self.loss_policy == LossPolicy::DropIncomplete {
                            res.dropped_incomplete = true;
                        } else {
                            res.partial_frame = true;
                        }
                        self.clear_staging();
                    }
                    if Self::is_seq_gap(cur, hdr.seq) {
                        res.seq_gap = true;
                    }
                    self.current_seq = Some(hdr.seq);
                }
                Some(_) => {
                    if hdr.offset < self.highest_offset {
                        res.ooo_packet = true;
                    }
                }
            }
        } else if self.covered_count > 0 && hdr.offset < self.highest_offset {
            res.ooo_packet = true;
        }

        if hdr.offset > self.highest_offset {
            self.highest_offset = hdr.offset;
        }

        // Write payload slice within bounds
        let start = hdr.offset as usize;
        if start < self.expected_bytes {
            let end = start.saturating_add(payload.len()).min(self.expected_bytes);
            let copy_len = end - start;
            self.staging[start..end].copy_from_slice(&payload[..copy_len]);
            for flag in &mut self.covered[start..end] {
                if !*flag {
                    *flag = true;
                    self.covered_count += 1;
                }
            }
        }

        if !hdr.is_push() {
            return Ok((None, res));
        }

        let complete = self.covered_count == self.expected_bytes;
        if hdr.seq != 0 {
            self.last_completed_seq = Some(hdr.seq);
        }
        self.current_seq = None;

        if !complete && self.loss_policy == LossPolicy::DropIncomplete {
            self.clear_staging();
            res.dropped_incomplete = true;
            return Ok((None, res));
        }

        if !complete {
            res.partial_frame = true;
        }

        let mut frame = Vec::with_capacity(self.expected_bytes / 3);
        for chunk in self.staging.chunks_exact(3) {
            frame.push(Rgb::new(chunk[0], chunk[1], chunk[2]));
        }
        self.clear_staging();
        res.completed_frame = true;
        Ok((Some(frame), res))
    }
}

/// Shared mutable receiver state synchronized with the control API.
pub struct DdpReceiverState {
    pub ddp_security: DdpSecurity,
    pub active_aead: Option<AeadSession>,
    pub has_active_session: bool,
    pub loss_policy: LossPolicy,
    pub reset_seq_requested: bool,
}

/// Async UDP receiver task that authenticates, reassembles, and pushes frames via callback.
pub async fn run_ddp_receiver<F>(
    socket: UdpSocket,
    total_pixels: usize,
    state: Arc<Mutex<DdpReceiverState>>,
    telemetry: Arc<TelemetryHub>,
    mut on_frame: F,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) where
    F: FnMut(Vec<Rgb>, bool),
{
    let mut buf = vec![0u8; 2048];
    let mut assembler = {
        let s = state.lock().unwrap();
        DdpAssembler::new(total_pixels, s.loss_policy)
    };

    loop {
        let recv = tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
                continue;
            }
            r = socket.recv_from(&mut buf) => r,
        };

        let (n, peer) = match recv {
            Ok(pair) => pair,
            Err(e) => {
                tracing::warn!(error = %e, "DDP UDP recv error");
                continue;
            }
        };
        let pkt = &buf[..n];

        let (ddp_bytes, explicit_session) = {
            let mut st = state.lock().unwrap();
            if st.reset_seq_requested {
                assembler.reset();
                st.reset_seq_requested = false;
            }
            assembler.set_loss_policy(st.loss_policy);

            match st.ddp_security {
                DdpSecurity::Aead => {
                    if !AeadOuterHeader::has_magic(pkt) {
                        telemetry.record_rejected_auth(n as u64);
                        tracing::debug!(peer = %peer, bytes = n, "dropped non-AEAD UDP packet while ddp_security=aead");
                        continue;
                    }
                    let Some(ref mut aead) = st.active_aead else {
                        telemetry.record_rejected_auth(n as u64);
                        tracing::debug!(peer = %peer, bytes = n, "dropped AEAD packet with no active session");
                        continue;
                    };
                    match aead.open_ddp(pkt) {
                        Ok((_inner, raw_ddp)) => (raw_ddp, true),
                        Err(reason) => {
                            telemetry.record_rejected_auth(n as u64);
                            tracing::debug!(peer = %peer, bytes = n, reason, "rejected AEAD UDP packet");
                            continue;
                        }
                    }
                }
                DdpSecurity::Plain => {
                    if n == 0 || !DdpHeader::is_ddp_v1(pkt[0]) {
                        telemetry.record_rejected_auth(n as u64);
                        continue;
                    }
                    (pkt.to_vec(), st.has_active_session)
                }
            }
        };

        telemetry.record_rx_packet(n as u64);

        match assembler.push_packet(&ddp_bytes) {
            Ok((maybe_frame, res)) => {
                if res.seq_gap {
                    telemetry.record_seq_gap();
                }
                if res.ooo_packet {
                    telemetry.record_ooo_packet();
                }
                if res.dropped_incomplete {
                    telemetry.record_dropped_incomplete();
                }
                if res.partial_frame {
                    telemetry.record_partial_frame();
                }
                if let Some(frame) = maybe_frame {
                    telemetry.record_rx_frame();
                    on_frame(frame, explicit_session);
                }
            }
            Err(reason) => {
                tracing::debug!(peer = %peer, reason, "malformed DDP packet");
            }
        }
    }
}

/// Encodes an `Rgb` pixel slice into standard DDP packets (optionally wrapped in AEAD).
pub fn encode_frame_packets(
    pixels: &[Rgb],
    ddp_seq: u8,
    aead: Option<&AeadSession>,
    pkt_counter: &mut u64,
) -> Result<Vec<Vec<u8>>, &'static str> {
    let mut rgb_bytes = Vec::with_capacity(pixels.len() * 3);
    for p in pixels {
        rgb_bytes.push(p.r);
        rgb_bytes.push(p.g);
        rgb_bytes.push(p.b);
    }

    let max_payload = if aead.is_some() {
        MAX_AEAD_DDP_PAYLOAD
    } else {
        MAX_PLAIN_DDP_PAYLOAD
    };

    if rgb_bytes.is_empty() {
        return Ok(Vec::new());
    }

    let total_chunks = rgb_bytes.len().div_ceil(max_payload);
    let mut packets = Vec::with_capacity(total_chunks);
    let mut offset = 0usize;

    for (idx, chunk) in rgb_bytes.chunks(max_payload).enumerate() {
        let is_last = idx + 1 == total_chunks;
        let hdr = DdpHeader::new(ddp_seq, offset as u32, chunk.len() as u16, is_last);
        let mut ddp = Vec::with_capacity(DDP_HEADER_LEN + chunk.len());
        ddp.extend_from_slice(&hdr.encode());
        ddp.extend_from_slice(chunk);

        if let Some(session) = aead {
            let ctr = *pkt_counter;
            *pkt_counter = pkt_counter.wrapping_add(1);
            packets.push(session.seal_ddp(ctr, ddp_seq, &ddp)?);
        } else {
            packets.push(ddp);
        }

        offset += chunk.len();
    }

    Ok(packets)
}

/// Blocking UDP sender helper used by `RemoteClientRenderer`.
pub struct DdpSender {
    socket: std::net::UdpSocket,
    target: SocketAddr,
    aead: Option<AeadSession>,
    ddp_seq: u8,
    pkt_counter: u64,
}

impl DdpSender {
    pub fn connect(target: SocketAddr, aead: Option<AeadSession>) -> io::Result<Self> {
        let bind_addr = if target.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = std::net::UdpSocket::bind(bind_addr)?;
        socket.set_nonblocking(false)?;
        Ok(Self {
            socket,
            target,
            aead,
            ddp_seq: 1,
            pkt_counter: 0,
        })
    }

    pub fn send_frame(&mut self, pixels: &[Rgb]) -> io::Result<()> {
        let seq = self.ddp_seq;
        self.ddp_seq = if self.ddp_seq >= 15 { 1 } else { self.ddp_seq + 1 };

        let packets = encode_frame_packets(pixels, seq, self.aead.as_ref(), &mut self.pkt_counter)
            .map_err(|e| io::Error::other(e.to_string()))?;

        for pkt in packets {
            self.socket.send_to(&pkt, self.target)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reassembles_5_packet_2000_led_frame() {
        let pixels: Vec<Rgb> = (0..2000)
            .map(|i| Rgb::new((i % 256) as u8, ((i * 3) % 256) as u8, ((i * 7) % 256) as u8))
            .collect();
        let mut ctr = 0;
        let pkts = encode_frame_packets(&pixels, 1, None, &mut ctr).unwrap();
        assert_eq!(pkts.len(), 5);

        let mut asm = DdpAssembler::new(2000, LossPolicy::ApplyPartial);
        let mut out = None;
        for (i, p) in pkts.iter().enumerate() {
            let (f, res) = asm.push_packet(p).unwrap();
            if i < 4 {
                assert!(f.is_none());
            } else {
                assert!(res.completed_frame);
                assert!(!res.partial_frame);
                out = f;
            }
        }
        assert_eq!(out.unwrap(), pixels);
    }

    #[test]
    fn apply_partial_vs_drop_incomplete() {
        let pixels = vec![Rgb::new(10, 20, 30); 1000];
        let mut ctr = 0;
        let pkts = encode_frame_packets(&pixels, 2, None, &mut ctr).unwrap();
        assert!(pkts.len() >= 3);

        // Drop middle packet
        let mut asm_partial = DdpAssembler::new(1000, LossPolicy::ApplyPartial);
        asm_partial.push_packet(&pkts[0]).unwrap();
        let (f, res) = asm_partial.push_packet(pkts.last().unwrap()).unwrap();
        assert!(f.is_some());
        assert!(res.partial_frame);

        let mut asm_drop = DdpAssembler::new(1000, LossPolicy::DropIncomplete);
        asm_drop.push_packet(&pkts[0]).unwrap();
        let (f, res) = asm_drop.push_packet(pkts.last().unwrap()).unwrap();
        assert!(f.is_none());
        assert!(res.dropped_incomplete);
    }

    #[test]
    fn seq_wraparound_from_15_to_1_has_no_gap() {
        let px = vec![Rgb::RED; 10];
        let mut ctr = 0;
        let p15 = encode_frame_packets(&px, 15, None, &mut ctr).unwrap();
        let p1 = encode_frame_packets(&px, 1, None, &mut ctr).unwrap();
        let p3 = encode_frame_packets(&px, 3, None, &mut ctr).unwrap();

        let mut asm = DdpAssembler::new(10, LossPolicy::ApplyPartial);
        let (_, r15) = asm.push_packet(&p15[0]).unwrap();
        assert!(!r15.seq_gap);
        let (_, r1) = asm.push_packet(&p1[0]).unwrap();
        assert!(!r1.seq_gap);
        let (_, r3) = asm.push_packet(&p3[0]).unwrap();
        assert!(r3.seq_gap);
    }

    #[test]
    fn aead_round_trip_tamper_and_forged_replay_defense() {
        let tx = AeadSession::generate().unwrap();
        let mut rx = AeadSession::from_parts(tx.key, tx.nonce_prefix, tx.session_tag);

        let px = vec![Rgb::GREEN; 50];
        let mut ctr = 1u64;
        let sealed = encode_frame_packets(&px, 1, Some(&tx), &mut ctr).unwrap();
        assert_eq!(sealed.len(), 1);

        // Tamper with outer header counter -> must fail AAD check AND must NOT advance replay window!
        let mut tampered_ctr = sealed[0].clone();
        tampered_ctr[15] ^= 0xFF;
        tampered_ctr[8] = 0x7F; // huge forged pkt_counter
        assert!(rx.open_ddp(&tampered_ctr).is_err());

        // Legitimate packet counter=1 must STILL succeed after forged huge-counter packet!
        let (inner, raw_ddp) = rx.open_ddp(&sealed[0]).unwrap();
        assert_eq!(inner.inner_type, INNER_TYPE_DDP);
        assert_eq!(inner.frame_seq, 1);
        assert!(DdpHeader::decode(&raw_ddp).is_ok());

        // Replaying packet counter=1 must now fail.
        assert!(rx.open_ddp(&sealed[0]).is_err());

        // Tampering with ciphertext tag must fail.
        let sealed2 = encode_frame_packets(&px, 2, Some(&tx), &mut ctr).unwrap();
        let mut bad_tag = sealed2[0].clone();
        let last = bad_tag.len() - 1;
        bad_tag[last] ^= 0x01;
        assert!(rx.open_ddp(&bad_tag).is_err());
    }
}
