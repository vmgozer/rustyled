//! `RemoteServer` daemon orchestrating HTTP/mTLS control plane, optional Prometheus
//! `/metrics` listener, DDP UDP receiver, bounded `FrameQueue`, watchdog, autonomous
//! playback, self-test, maintenance interlock, and graceful `Ctrl+C` blanking.

use crate::filler::FrameContext;
use crate::frame_queue::FrameQueue;
use crate::framebuffer::{FrameBuffer, MatrixConfig, MatrixMapper, Rgb};
use crate::protocol::{
    validate_security_pair, ControlSecurity, ControllerMode, DdpSecurity, IdleAction,
};
use crate::remote::api::{
    build_control_router, build_metrics_router, build_mtls_server_config, AppState,
    PlaybackRequest, ServerCommand,
};
use crate::remote::ddp::{run_ddp_receiver, DdpReceiverState};
use crate::remote::playlist::{PlaylistData, PlaylistStore};
use crate::remote::telemetry::{init_tracing, TelemetryHub};
use crate::remote::RemoteServerConfig;
use crate::renderer::{FrameRenderer, RenderEvent};
use crate::sequencer::{PatternSequence, PatternSequencer, RepeatCount, SequenceStep};
use axum::Router;
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;

enum ActivePlayback {
    Procedural {
        sequencer: PatternSequencer,
        brightness: u8,
    },
    RawClip {
        fps: u64,
        width: usize,
        height: usize,
        rgb_bytes: Vec<u8>,
        frame_idx: usize,
        loops_done: usize,
        loop_mode: RepeatCount,
        brightness: u8,
        accum: Duration,
    },
}

struct ActiveSelfTest {
    sequencer: PatternSequencer,
    brightness: u8,
    remaining: Duration,
}

/// Runs the Phase 2 remote controller daemon until `Ctrl+C` or renderer exit.
pub fn run_remote_server(
    matrix: MatrixConfig,
    server_cfg: RemoteServerConfig,
    mut renderer: Box<dyn FrameRenderer>,
) -> io::Result<()> {
    validate_security_pair(server_cfg.control_security, server_cfg.ddp_security)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;

    init_tracing(
        &server_cfg.log_level,
        &server_cfg.log_format,
        server_cfg.log_file.as_deref(),
    );

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| io::Error::other(format!("tokio runtime error: {e}")))?;

    let _guard = rt.enter();

    let tls_acceptor = if server_cfg.control_security == ControlSecurity::Mtls {
        let cert = server_cfg.tls_cert.as_deref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "control_security=mtls requires tls_cert",
            )
        })?;
        let key = server_cfg.tls_key.as_deref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "control_security=mtls requires tls_key",
            )
        })?;
        let ca = server_cfg.client_ca.as_deref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "control_security=mtls requires client_ca",
            )
        })?;
        Some(TlsAcceptor::from(build_mtls_server_config(cert, key, ca)?))
    } else {
        tracing::warn!("control_security=plain enabled — HTTP control plane is UNENCRYPTED");
        None
    };

    if server_cfg.ddp_security == DdpSecurity::Plain {
        tracing::warn!("ddp_security=plain enabled — UDP pixel stream is UNAUTHENTICATED");
    }

    let initial_mode = if server_cfg.start_in_maintenance {
        ControllerMode::Maintenance
    } else {
        ControllerMode::Idle
    };
    let output_enabled = !server_cfg.start_in_maintenance;

    let telemetry = Arc::new(TelemetryHub::new(
        initial_mode,
        output_enabled,
        server_cfg.buffer_depth,
        server_cfg.max_fps,
        server_cfg.wire_time_us,
        server_cfg.max_brightness,
    ));

    let ddp_state = Arc::new(Mutex::new(DdpReceiverState {
        ddp_security: server_cfg.ddp_security,
        active_aead: None,
        has_active_session: false,
        loss_policy: server_cfg.loss_policy,
        reset_seq_requested: false,
    }));

    let queue = Arc::new(Mutex::new(FrameQueue::new(server_cfg.buffer_depth)));
    let state = Arc::new(AppState::new(
        matrix.clone(),
        server_cfg.clone(),
        Arc::clone(&telemetry),
        Arc::clone(&ddp_state),
    ));

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    // 1. Bind & spawn DDP UDP receiver
    let udp_socket = rt.block_on(UdpSocket::bind(&server_cfg.ddp_bind))?;
    let udp_local = udp_socket.local_addr()?;
    {
        let queue_cb = Arc::clone(&queue);
        let state_cb = Arc::clone(&state);
        let tel_cb = Arc::clone(&telemetry);
        let ddp_state_task = Arc::clone(&ddp_state);
        let rx_shutdown = shutdown_rx.clone();
        let total_pixels = matrix.logical_pixels();

        rt.spawn(run_ddp_receiver(
            udp_socket,
            total_pixels,
            ddp_state_task,
            Arc::clone(&telemetry),
            move |frame, explicit_session| {
                let mut core = state_cb.core.lock().unwrap();
                if core.mode == ControllerMode::Maintenance {
                    tel_cb.record_gated_frame();
                    return;
                }
                // Update watchdog timestamps & implicit plain-DDP streaming transition
                core.last_udp_frame_at = Some(Instant::now());
                core.hold_started_at = None;
                if let Some(ref mut sess) = core.active_session {
                    sess.stall_last_rx_packets = tel_cb.rx_packets();
                    sess.stall_last_progress = Instant::now();
                }
                if core.mode == ControllerMode::Idle
                    && (explicit_session || state_cb.server_cfg.ddp_security == DdpSecurity::Plain)
                {
                    core.pending_commands.push(ServerCommand::StartStream);
                }
                drop(core);

                let mut q = queue_cb.lock().unwrap();
                let overrun = q.push(frame);
                tel_cb.set_queue_stats(q.len(), q.capacity());
                drop(q);
                if overrun {
                    tel_cb.record_overrun();
                    let snap = tel_cb.snapshot();
                    tracing::warn!(
                        queue = %format!("{}/{}", snap.queue_depth, snap.buffer_capacity),
                        overrun = snap.dropped_overrun,
                        rx_frames = snap.rx_frames,
                        rendered = snap.rendered_frames,
                        "frame queue overrun (dropped oldest)"
                    );
                }
            },
            rx_shutdown,
        ));
    }

    // 2. Bind & spawn HTTP/mTLS control plane
    let http_listener = rt.block_on(TcpListener::bind(&server_cfg.http_bind))?;
    let http_local = http_listener.local_addr()?;
    let control_router = build_control_router(Arc::clone(&state));
    {
        let mut rx_shutdown = shutdown_rx.clone();
        rt.spawn(async move {
            loop {
                let accept = tokio::select! {
                    _ = rx_shutdown.changed() => {
                        if *rx_shutdown.borrow() {
                            break;
                        }
                        continue;
                    }
                    r = http_listener.accept() => r,
                };
                let (stream, peer) = match accept {
                    Ok(p) => p,
                    Err(e) => {
                        tracing::warn!(error = %e, "HTTP accept error");
                        continue;
                    }
                };
                let router = control_router.clone();
                let acceptor = tls_acceptor.clone();
                tokio::spawn(async move {
                    if let Some(acc) = acceptor {
                        match acc.accept(stream).await {
                            Ok(tls_stream) => {
                                serve_hyper_conn(TokioIo::new(tls_stream), router).await;
                            }
                            Err(e) => {
                                tracing::warn!(peer = %peer, error = %e, "mTLS handshake rejected");
                            }
                        }
                    } else {
                        serve_hyper_conn(TokioIo::new(stream), router).await;
                    }
                });
            }
        });
    }

    // 3. Optional internal Prometheus `/metrics` listener
    let metrics_local = if server_cfg.prometheus_enabled && server_cfg.features.prometheus_metrics {
        let listener = rt.block_on(TcpListener::bind(&server_cfg.metrics_bind))?;
        let local = listener.local_addr()?;
        let metrics_router = build_metrics_router(Arc::clone(&state));
        let mut rx_shutdown = shutdown_rx.clone();
        rt.spawn(async move {
            loop {
                let accept = tokio::select! {
                    _ = rx_shutdown.changed() => {
                        if *rx_shutdown.borrow() {
                            break;
                        }
                        continue;
                    }
                    r = listener.accept() => r,
                };
                let (stream, _) = match accept {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                let router = metrics_router.clone();
                tokio::spawn(async move {
                    serve_hyper_conn(TokioIo::new(stream), router).await;
                });
            }
        });
        Some(local)
    } else {
        None
    };

    // 4. Ctrl+C signal listener
    let ctrl_c_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let flag = Arc::clone(&ctrl_c_flag);
        rt.spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });
    }

    tracing::info!(
        controller = %server_cfg.controller_name,
        renderer = renderer.name(),
        http = %http_local,
        ddp = %udp_local,
        metrics = ?metrics_local,
        control_security = %server_cfg.control_security,
        ddp_security = %server_cfg.ddp_security,
        maintenance = server_cfg.start_in_maintenance,
        max_brightness = server_cfg.max_brightness,
        "remote controller daemon ready"
    );

    // 5. Render loop on main thread (required for `winit` desktop simulator!)
    let mapper = MatrixMapper::from_config(&matrix);
    let mut fb = FrameBuffer::new(matrix.width, matrix.height);
    let mut mode = initial_mode;
    let mut output_enabled = output_enabled;
    let mut active_playback: Option<ActivePlayback> = None;
    let mut active_self_test: Option<ActiveSelfTest> = None;
    let mut needs_blank_flush = false;
    let mut stream_primed = false;
    let mut last_frame_time = Instant::now();
    let run_start = last_frame_time;
    let mut next_tick = last_frame_time;
    let mut frame_index: u32 = 0;
    let mut fps_window_start = Instant::now();
    let mut fps_window_frames: u64 = 0;

    loop {
        if ctrl_c_flag.load(std::sync::atomic::Ordering::SeqCst) {
            tracing::info!("shutdown signal received");
            break;
        }

        let tick_start = Instant::now();
        let dt = tick_start.duration_since(last_frame_time);
        last_frame_time = tick_start;

        // Drain queued commands & run watchdogs
        let (commands, target_fps, active_brightness) = {
            let mut core = state.core.lock().unwrap();
            let now = Instant::now();

            // Session lease TTL expiration check
            let lease_expired = core
                .active_session
                .as_ref()
                .map(|s| now >= s.expires_at)
                .unwrap_or(false);
            if lease_expired {
                tracing::warn!("active writer session lease expired — revoking key");
                state.revoke_active_session(&mut core);
                if core.mode == ControllerMode::Streaming {
                    core.pending_commands
                        .push(ServerCommand::StopStream { blank: true });
                }
            }

            // Stream stall teardown check (decoupled from lease renewal & idle blanking)
            let stall_timeout = server_cfg.stream_stall_timeout_secs;
            if stall_timeout > 0.0 {
                let rx_now = telemetry.rx_packets();
                let stalled = if let Some(ref mut sess) = core.active_session {
                    if sess.stream_started {
                        if rx_now > sess.stall_last_rx_packets {
                            sess.stall_last_rx_packets = rx_now;
                            sess.stall_last_progress = now;
                            false
                        } else {
                            now.duration_since(sess.stall_last_progress)
                                >= Duration::from_secs_f64(stall_timeout)
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                if stalled {
                    tracing::warn!(
                        timeout_secs = stall_timeout,
                        "UDP stream stalled — tearing down session and revoking key"
                    );
                    telemetry.record_stream_stall_teardown();
                    state.revoke_active_session(&mut core);
                    core.pending_commands
                        .push(ServerCommand::StopStream { blank: true });
                }
            }

            // Idle watchdog (applies strictly to live streaming mode, never interrupts playback!)
            if core.mode == ControllerMode::Streaming && core.session_config.idle_timeout_secs > 0.0
            {
                if let Some(last_rx) = core.last_udp_frame_at {
                    let idle_elapsed = now.duration_since(last_rx);
                    if idle_elapsed >= Duration::from_secs_f64(core.session_config.idle_timeout_secs)
                    {
                        match core.session_config.idle_action {
                            IdleAction::Blank => {
                                tracing::info!("idle timeout reached — blanking output");
                                core.pending_commands
                                    .push(ServerCommand::StopStream { blank: true });
                                core.last_udp_frame_at = None;
                            }
                            IdleAction::HoldThenBlank => {
                                let hold_start = *core.hold_started_at.get_or_insert(now);
                                if now.duration_since(hold_start)
                                    >= Duration::from_secs_f64(core.session_config.idle_hold_secs)
                                {
                                    tracing::info!("idle hold timeout reached — blanking output");
                                    core.pending_commands
                                        .push(ServerCommand::StopStream { blank: true });
                                    core.last_udp_frame_at = None;
                                    core.hold_started_at = None;
                                }
                            }
                        }
                    }
                }
            }

            let cmds = std::mem::take(&mut core.pending_commands);
            (
                cmds,
                core.session_config.target_fps.max(1),
                core.session_config.brightness,
            )
        };

        for cmd in commands {
            match cmd {
                ServerCommand::Clear => {
                    active_playback = None;
                    active_self_test = None;
                    queue.lock().unwrap().clear();
                    if mode != ControllerMode::Maintenance {
                        mode = ControllerMode::Idle;
                        needs_blank_flush = true;
                    }
                }
                ServerCommand::Reset {
                    reengage_maintenance,
                } => {
                    active_playback = None;
                    active_self_test = None;
                    queue.lock().unwrap().resize_and_clear(server_cfg.buffer_depth);
                    if reengage_maintenance {
                        if output_enabled {
                            // Best-effort single blank before isolating outputs
                            fb.clear(Rgb::BLACK);
                            let _ = renderer.render(&fb, 0, "maintenance-blank", false);
                        }
                        mode = ControllerMode::Maintenance;
                        output_enabled = false;
                        needs_blank_flush = false;
                    } else {
                        mode = ControllerMode::Idle;
                        output_enabled = true;
                        needs_blank_flush = true;
                    }
                }
                ServerCommand::StartStream => {
                    if mode != ControllerMode::Maintenance {
                        active_playback = None;
                        active_self_test = None;
                        if mode != ControllerMode::Streaming {
                            stream_primed = false;
                        }
                        mode = ControllerMode::Streaming;
                    }
                }
                ServerCommand::StopStream { blank } => {
                    queue.lock().unwrap().clear();
                    stream_primed = false;
                    if mode != ControllerMode::Maintenance {
                        mode = ControllerMode::Idle;
                        if blank {
                            needs_blank_flush = true;
                        }
                    }
                }
                ServerCommand::StartPlayback(req) => {
                    if mode != ControllerMode::Maintenance {
                        active_self_test = None;
                        queue.lock().unwrap().clear();
                        let pb = {
                            let core = state.core.lock().unwrap();
                            match req {
                                PlaybackRequest::Procedural {
                                    playlist_id,
                                    order,
                                    loop_mode,
                                    brightness,
                                    ..
                                } => core.playlists.get(&playlist_id).and_then(|entry| {
                                    let seed = tick_start.elapsed().as_nanos() as u64
                                        ^ frame_index as u64;
                                    entry
                                        .data
                                        .to_pattern_sequence(order, loop_mode, seed)
                                        .ok()
                                        .map(|seq| ActivePlayback::Procedural {
                                            sequencer: PatternSequencer::new(seq, mapper.clone()),
                                            brightness,
                                        })
                                }),
                                PlaybackRequest::RawClip {
                                    playlist_id,
                                    loop_mode,
                                    brightness,
                                    ..
                                } => core.playlists.get(&playlist_id).and_then(|entry| match &entry.data {
                                    PlaylistData::RawClip {
                                        fps,
                                        width,
                                        height,
                                        rgb_bytes,
                                    } => Some(ActivePlayback::RawClip {
                                        fps: *fps,
                                        width: *width,
                                        height: *height,
                                        rgb_bytes: rgb_bytes.clone(),
                                        frame_idx: 0,
                                        loops_done: 0,
                                        loop_mode,
                                        brightness,
                                        accum: Duration::ZERO,
                                    }),
                                    _ => None,
                                }),
                            }
                        };
                        if let Some(p) = pb {
                            active_playback = Some(p);
                            mode = ControllerMode::Playback;
                        }
                    }
                }
                ServerCommand::StopPlayback { blank } => {
                    active_playback = None;
                    if mode != ControllerMode::Maintenance {
                        mode = ControllerMode::Idle;
                        if blank {
                            needs_blank_flush = true;
                        }
                    }
                }
                ServerCommand::StartSelfTest(req) => {
                    if mode != ControllerMode::Maintenance {
                        active_playback = None;
                        queue.lock().unwrap().clear();
                        let seq = if let Some(pat) = req.pattern {
                            Some(PatternSequence {
                                steps: vec![SequenceStep::infinite(pat)],
                                loop_mode: RepeatCount::Infinite,
                            })
                        } else if let Some(ref pid) = req.playlist_id {
                            let core = state.core.lock().unwrap();
                            core.playlists.get(pid).and_then(|e| {
                                e.data
                                    .to_pattern_sequence(
                                        crate::remote::playlist::PlaybackOrder::Sequential,
                                        RepeatCount::Infinite,
                                        0,
                                    )
                                    .ok()
                            })
                        } else {
                            None
                        };
                        if let Some(s) = seq {
                            active_self_test = Some(ActiveSelfTest {
                                sequencer: PatternSequencer::new(s, mapper.clone()),
                                brightness: req.brightness,
                                remaining: req.duration,
                            });
                            mode = ControllerMode::SelfTest;
                        }
                    }
                }
                ServerCommand::EnableMaintenance { blank_first } => {
                    active_playback = None;
                    active_self_test = None;
                    queue.lock().unwrap().clear();
                    if blank_first && output_enabled {
                        fb.clear(Rgb::BLACK);
                        let _ = renderer.render(&fb, 0, "maintenance-blank", false);
                    }
                    mode = ControllerMode::Maintenance;
                    output_enabled = false;
                    needs_blank_flush = false;
                }
                ServerCommand::DisableMaintenance => {
                    mode = ControllerMode::Idle;
                    output_enabled = true;
                    needs_blank_flush = false;
                }
                ServerCommand::ReconfigureQueue {
                    buffer_depth,
                    reset_seq,
                } => {
                    let mut q = queue.lock().unwrap();
                    q.resize_and_clear(buffer_depth);
                    telemetry.set_queue_stats(q.len(), q.capacity());
                    if reset_seq {
                        ddp_state.lock().unwrap().reset_seq_requested = true;
                    }
                }
            }

            let mut core = state.core.lock().unwrap();
            core.mode = mode;
            core.output_enabled = output_enabled;
            telemetry.set_mode(mode, output_enabled);
        }

        let mut should_exit = false;

        // Render according to current mode
        match mode {
            ControllerMode::Maintenance => {
                // Fail-safe interlock: NEVER issue SPI DMA writes on physical hardware.
                // On desktop simulator, keep pumping the window so it opens and handles close events.
                if !renderer.is_physical() {
                    fb.clear(Rgb::BLACK);
                    let outcome = renderer.render(&fb, 0, "maintenance", false)?;
                    for ev in outcome.events {
                        if ev == RenderEvent::Exit {
                            should_exit = true;
                        }
                    }
                }
            }
            ControllerMode::Idle => {
                if needs_blank_flush || !renderer.is_physical() {
                    if needs_blank_flush {
                        fb.clear(Rgb::BLACK);
                    }
                    let r_start = Instant::now();
                    let outcome = renderer.render(&fb, 0, "idle", false)?;
                    if needs_blank_flush {
                        telemetry.record_rendered_frame(r_start.elapsed().as_micros() as u64);
                        fps_window_frames += 1;
                        needs_blank_flush = false;
                    }
                    for ev in outcome.events {
                        if ev == RenderEvent::Exit {
                            should_exit = true;
                        }
                    }
                }
            }
            ControllerMode::Streaming => {
                let (maybe_frame, q_len, q_cap) = {
                    let mut q = queue.lock().unwrap();
                    let len_before = q.len();
                    let cap = q.capacity();
                    let prebuffer = cap.div_ceil(2).max(1);
                    let f = if !stream_primed && len_before < prebuffer {
                        None
                    } else {
                        q.pop()
                    };
                    let len_after = q.len();
                    telemetry.set_queue_stats(len_after, cap);
                    (f, len_after, cap)
                };
                if let Some(frame) = maybe_frame {
                    if !stream_primed {
                        tracing::info!(
                            queue = %format!("{q_len}/{q_cap}"),
                            "stream primed — starting playback from jitter cushion"
                        );
                    }
                    stream_primed = true;
                    fb.copy_scaled_from(&frame, active_brightness);
                    let r_start = Instant::now();
                    let outcome = renderer.render(&fb, active_brightness, "remote-stream", false)?;
                    telemetry.record_rendered_frame(r_start.elapsed().as_micros() as u64);
                    fps_window_frames += 1;
                    for ev in outcome.events {
                        if ev == RenderEvent::Exit {
                            should_exit = true;
                        }
                    }
                } else if stream_primed {
                    telemetry.record_underrun();
                    let snap = telemetry.snapshot();
                    let last_rx_ms = state
                        .core
                        .lock()
                        .unwrap()
                        .last_udp_frame_at
                        .map(|t| t.elapsed().as_millis() as u64);
                    tracing::warn!(
                        queue = %format!("{q_len}/{q_cap}"),
                        underrun = snap.underruns,
                        rx_frames = snap.rx_frames,
                        rendered = snap.rendered_frames,
                        last_rx_ms = ?last_rx_ms,
                        fps = format_args!("{:.1}", snap.measured_fps),
                        "frame queue underrun"
                    );
                    if !renderer.is_physical() {
                        let outcome = renderer.render(
                            &fb,
                            active_brightness,
                            "remote-stream (underrun)",
                            false,
                        )?;
                        for ev in outcome.events {
                            if ev == RenderEvent::Exit {
                                should_exit = true;
                            }
                        }
                    }
                } else if !renderer.is_physical() {
                    let outcome = renderer.render(
                        &fb,
                        active_brightness,
                        "remote-stream (waiting)",
                        false,
                    )?;
                    for ev in outcome.events {
                        if ev == RenderEvent::Exit {
                            should_exit = true;
                        }
                    }
                }
            }
            ControllerMode::SelfTest => {
                let mut done = false;
                let mut title = "self-test".to_owned();
                let mut bright = active_brightness;
                if let Some(ref mut st) = active_self_test {
                    bright = st.brightness;
                    let ctx = FrameContext {
                        frame_index,
                        elapsed: tick_start.duration_since(run_start),
                        dt,
                        brightness: st.brightness,
                    };
                    st.sequencer.fill(&mut fb, &ctx);
                    title = format!("self-test:{}", st.sequencer.active_name());
                    st.remaining = st.remaining.saturating_sub(dt);
                    if st.remaining.is_zero() || st.sequencer.is_finished() {
                        done = true;
                    }
                }
                let r_start = Instant::now();
                let outcome = renderer.render(&fb, bright, &title, false)?;
                telemetry.record_rendered_frame(r_start.elapsed().as_micros() as u64);
                fps_window_frames += 1;
                for ev in outcome.events {
                    if ev == RenderEvent::Exit {
                        should_exit = true;
                    }
                }
                if done {
                    active_self_test = None;
                    mode = ControllerMode::Idle;
                    needs_blank_flush = true;
                    let mut core = state.core.lock().unwrap();
                    core.mode = mode;
                    telemetry.set_mode(mode, output_enabled);
                }
            }
            ControllerMode::Playback => {
                let mut done = false;
                let mut title = "playback".to_owned();
                let mut bright = active_brightness;
                if let Some(ref mut pb) = active_playback {
                    match pb {
                        ActivePlayback::Procedural {
                            sequencer,
                            brightness,
                        } => {
                            bright = *brightness;
                            let ctx = FrameContext {
                                frame_index,
                                elapsed: tick_start.duration_since(run_start),
                                dt,
                                brightness: *brightness,
                            };
                            sequencer.fill(&mut fb, &ctx);
                            title = format!("playback:{}", sequencer.active_name());
                            if sequencer.is_finished() {
                                done = true;
                            }
                        }
                        ActivePlayback::RawClip {
                            fps,
                            width,
                            height,
                            rgb_bytes,
                            frame_idx,
                            loops_done,
                            loop_mode,
                            brightness,
                            accum,
                        } => {
                            bright = *brightness;
                            let frame_len = (*width) * (*height) * 3;
                            let total_frames = if frame_len > 0 {
                                rgb_bytes.len() / frame_len
                            } else {
                                0
                            };
                            if total_frames == 0 {
                                done = true;
                            } else {
                                let step_dur = Duration::from_micros(1_000_000 / (*fps).max(1));
                                *accum += dt;
                                while *accum >= step_dur {
                                    *accum -= step_dur;
                                    *frame_idx += 1;
                                    if *frame_idx >= total_frames {
                                        *frame_idx = 0;
                                        *loops_done += 1;
                                        if let RepeatCount::Times(n) = *loop_mode {
                                            if *loops_done >= n {
                                                done = true;
                                                break;
                                            }
                                        }
                                    }
                                }
                                let start = (*frame_idx) * frame_len;
                                let slice = &rgb_bytes[start..start + frame_len];
                                let pixels: Vec<Rgb> = slice
                                    .chunks_exact(3)
                                    .map(|c| Rgb::new(c[0], c[1], c[2]))
                                    .collect();
                                fb.copy_scaled_from(&pixels, *brightness);
                                title = "playback:raw-clip".into();
                            }
                        }
                    }
                }
                let r_start = Instant::now();
                let outcome = renderer.render(&fb, bright, &title, false)?;
                telemetry.record_rendered_frame(r_start.elapsed().as_micros() as u64);
                fps_window_frames += 1;
                for ev in outcome.events {
                    if ev == RenderEvent::Exit {
                        should_exit = true;
                    }
                }
                if done {
                    active_playback = None;
                    mode = ControllerMode::Idle;
                    needs_blank_flush = true;
                    let mut core = state.core.lock().unwrap();
                    core.mode = mode;
                    core.active_playlist_info = None;
                    telemetry.set_mode(mode, output_enabled);
                }
            }
        }

        if fps_window_start.elapsed() >= Duration::from_secs(1) {
            let secs = fps_window_start.elapsed().as_secs_f64();
            telemetry.set_measured_fps((fps_window_frames as f64) / secs);
            fps_window_start = Instant::now();
            fps_window_frames = 0;
        }

        if should_exit {
            break;
        }

        frame_index = frame_index.wrapping_add(1);

        let budget = Duration::from_micros(1_000_000 / target_fps);
        next_tick += budget;
        let now = Instant::now();
        if next_tick > now {
            std::thread::sleep(next_tick - now);
        } else if now.duration_since(next_tick) > budget.saturating_mul(2) {
            // Avoid catch-up burst after a stall/pause
            next_tick = now;
        }
    }

    // Graceful shutdown: blank LEDs unless in maintenance mode (keep outputs isolated)
    if mode != ControllerMode::Maintenance && output_enabled {
        fb.clear(Rgb::BLACK);
        let _ = renderer.render(&fb, 0, "shutdown", false);
    }
    let _ = shutdown_tx.send(true);
    rt.shutdown_timeout(Duration::from_secs(1));
    Ok(())
}

async fn serve_hyper_conn<I>(io: I, router: Router)
where
    I: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let svc = hyper_util::service::TowerToHyperService::new(router);
    if let Err(e) = http1::Builder::new().serve_connection(io, svc).await {
        tracing::debug!(error = %e, "HTTP connection closed with error");
    }
}
