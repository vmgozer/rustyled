//! `RemoteClientRenderer` implementing Phase 1's `FrameRenderer` trait.
//!
//! Negotiates capabilities/session/config over mTLS (or opt-in plain HTTP), enforces
//! server-mandated security (no silent downgrade), runs a background lease-renewal
//! heartbeat + SSE telemetry listener, and streams flat contiguous `RGB24` pixels
//! over UDP `4048` (AEAD or plain DDP).

use crate::framebuffer::FrameBuffer;
use crate::protocol::{
    validate_security_pair, ControlSecurity, DdpSecurity, AEAD_KEY_LEN, AEAD_NONCE_PREFIX_LEN,
};
use crate::remote::api::build_mtls_client_config;
use crate::remote::ddp::{AeadSession, DdpSender};
use crate::remote::telemetry::init_tracing;
use crate::remote::RemoteClientConfig;
use crate::renderer::{FrameRenderer, RenderOutcome};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::http::{header, Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use serde_json::Value;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

/// Streams rendered `FrameBuffer` pixels to a remote `rustyled --serve` controller.
pub struct RemoteClientRenderer {
    cfg: RemoteClientConfig,
    session_id: String,
    tls_connector: Option<TlsConnector>,
    sender: DdpSender,
    stop_flag: Arc<AtomicBool>,
    heartbeat_handle: Option<JoinHandle<()>>,
    sse_handle: Option<JoinHandle<()>>,
    rt: tokio::runtime::Runtime,
}

impl RemoteClientRenderer {
    /// Connects to the remote controller, validates security policy, acquires a lease,
    /// negotiates stream parameters, and starts streaming.
    pub fn connect(cfg: RemoteClientConfig) -> io::Result<Self> {
        init_tracing(&cfg.log_level, &cfg.log_format, cfg.log_file.as_deref());
        validate_security_pair(cfg.control_security, cfg.ddp_security)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;

        if cfg.control_security == ControlSecurity::Plain && !cfg.allow_insecure {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "control_security=plain requires explicit allow_insecure / --allow-insecure opt-in",
            ));
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| io::Error::other(format!("client tokio runtime: {e}")))?;

        let tls_connector = if cfg.control_security == ControlSecurity::Mtls {
            let cert = cfg.tls_cert.as_deref().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "control_security=mtls requires client tls_cert",
                )
            })?;
            let key = cfg.tls_key.as_deref().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "control_security=mtls requires client tls_key",
                )
            })?;
            let ca = cfg.server_ca.as_deref().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "control_security=mtls requires server_ca",
                )
            })?;
            Some(TlsConnector::from(build_mtls_client_config(cert, key, ca)?))
        } else {
            None
        };

        // 1. Discover & enforce server capabilities (no downgrade!)
        let (status, caps_body) = rt.block_on(http_request(
            &cfg,
            tls_connector.as_ref(),
            Method::GET,
            "/api/v1/capabilities",
            None,
            None,
        ))?;
        if status != StatusCode::OK {
            return Err(io::Error::other(format!(
                "GET /api/v1/capabilities returned {status}: {caps_body}"
            )));
        }
        let caps: Value = serde_json::from_str(&caps_body)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("caps JSON: {e}")))?;

        let server_ctrl_enabled = caps["security"]["control"]["enabled"]
            .as_bool()
            .unwrap_or(true);
        let server_ddp_mode = caps["security"]["data"]["mode"]
            .as_str()
            .unwrap_or("aead");
        if server_ctrl_enabled && cfg.control_security != ControlSecurity::Mtls {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "server mandates mTLS control security (downgrade refused)",
            ));
        }
        if !server_ctrl_enabled && !cfg.allow_insecure {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "server uses plain HTTP; pass --allow-insecure to confirm",
            ));
        }
        if server_ddp_mode == "aead" && cfg.ddp_security != DdpSecurity::Aead {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "server mandates AEAD DDP security (downgrade refused)",
            ));
        }
        if server_ddp_mode == "plain" && !cfg.allow_insecure {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "server uses plain DDP; pass --allow-insecure to confirm",
            ));
        }

        // 2. Acquire exclusive session lease
        let sess_req = serde_json::json!({ "client_name": cfg.client_name }).to_string();
        let (status, sess_body) = rt.block_on(http_request(
            &cfg,
            tls_connector.as_ref(),
            Method::POST,
            "/api/v1/session",
            None,
            Some(sess_req),
        ))?;
        if status != StatusCode::OK {
            return Err(io::Error::other(format!(
                "POST /api/v1/session returned {status}: {sess_body}"
            )));
        }
        let sess: Value = serde_json::from_str(&sess_body)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("session JSON: {e}")))?;
        let session_id = sess["session_id"]
            .as_str()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing session_id"))?
            .to_owned();
        let expires_in = sess["expires_in_secs"].as_f64().unwrap_or(30.0);

        let aead = if server_ddp_mode == "aead" {
            let key_b64 = sess["session_key_b64"].as_str().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing session_key_b64")
            })?;
            let prefix_b64 = sess["nonce_prefix_b64"].as_str().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing nonce_prefix_b64")
            })?;
            let tag_b64 = sess["session_tag_b64"].as_str().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing session_tag_b64")
            })?;
            let key_vec = B64
                .decode(key_b64)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let prefix_vec = B64
                .decode(prefix_b64)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let tag_vec = B64
                .decode(tag_b64)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let key: [u8; AEAD_KEY_LEN] = key_vec
                .try_into()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad AEAD key len"))?;
            let prefix: [u8; AEAD_NONCE_PREFIX_LEN] = prefix_vec
                .try_into()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad nonce_prefix len"))?;
            let tag: [u8; 4] = tag_vec
                .try_into()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad session_tag len"))?;
            Some(AeadSession::from_parts(key, prefix, tag))
        } else {
            None
        };

        // 3. Negotiate session config (fails fast on 422)
        let cfg_payload = serde_json::json!({
            "target_fps": cfg.target_fps,
            "brightness": cfg.brightness,
            "buffer_depth": cfg.buffer_depth,
            "loss_policy": cfg.loss_policy.as_str(),
            "pixel_format": "rgb24",
            "idle_timeout_secs": 5.0,
            "idle_action": "blank",
            "idle_hold_secs": 10.0
        })
        .to_string();
        let (status, cfg_resp) = rt.block_on(http_request(
            &cfg,
            tls_connector.as_ref(),
            Method::PUT,
            "/api/v1/config",
            Some(&session_id),
            Some(cfg_payload),
        ))?;
        if status != StatusCode::OK {
            let _ = rt.block_on(http_request(
                &cfg,
                tls_connector.as_ref(),
                Method::DELETE,
                "/api/v1/session",
                Some(&session_id),
                None,
            ));
            return Err(io::Error::other(format!(
                "PUT /api/v1/config returned {status}: {cfg_resp}"
            )));
        }

        // 4. Start stream (fails fast on 423 Locked in maintenance mode)
        let (status, start_resp) = rt.block_on(http_request(
            &cfg,
            tls_connector.as_ref(),
            Method::POST,
            "/api/v1/stream/start",
            Some(&session_id),
            None,
        ))?;
        if status != StatusCode::OK {
            let _ = rt.block_on(http_request(
                &cfg,
                tls_connector.as_ref(),
                Method::DELETE,
                "/api/v1/session",
                Some(&session_id),
                None,
            ));
            return Err(io::Error::other(format!(
                "POST /api/v1/stream/start returned {status}: {start_resp}"
            )));
        }

        // 5. Connect UDP DDP sender
        let target: SocketAddr = (cfg.host.as_str(), cfg.ddp_port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "cannot resolve DDP target"))?;
        let sender = DdpSender::connect(target, aead)?;

        // 6. Background lease-renewal heartbeat
        let stop_flag = Arc::new(AtomicBool::new(false));
        let heartbeat_handle = {
            let cfg_h = cfg.clone();
            let tls_h = tls_connector.clone();
            let sid_h = session_id.clone();
            let stop_h = Arc::clone(&stop_flag);
            let renew_every = Duration::from_secs_f64((expires_in / 3.0).clamp(1.0, 10.0));
            std::thread::spawn(move || {
                let Ok(rt_h) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                while !stop_h.load(Ordering::Relaxed) {
                    std::thread::sleep(renew_every);
                    if stop_h.load(Ordering::Relaxed) {
                        break;
                    }
                    let res = rt_h.block_on(http_request(
                        &cfg_h,
                        tls_h.as_ref(),
                        Method::POST,
                        "/api/v1/session/renew",
                        Some(&sid_h),
                        None,
                    ));
                    if let Err(e) = res {
                        tracing::warn!(error = %e, "remote session renew error");
                    }
                }
            })
        };

        // 7. Background SSE telemetry listener (best-effort)
        let sse_enabled = caps["enabled_features"]["sse_telemetry"]
            .as_bool()
            .unwrap_or(false);
        let sse_handle = if sse_enabled {
            let cfg_s = cfg.clone();
            let tls_s = tls_connector.clone();
            let stop_s = Arc::clone(&stop_flag);
            Some(std::thread::spawn(move || {
                let Ok(rt_s) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let _ = rt_s.block_on(listen_sse(&cfg_s, tls_s.as_ref(), stop_s));
            }))
        } else {
            None
        };

        Ok(Self {
            cfg,
            session_id,
            tls_connector,
            sender,
            stop_flag,
            heartbeat_handle: Some(heartbeat_handle),
            sse_handle,
            rt,
        })
    }
}

impl FrameRenderer for RemoteClientRenderer {
    fn name(&self) -> &str {
        "remote-client"
    }

    fn render(
        &mut self,
        fb: &FrameBuffer,
        _brightness: u8,
        _pattern_name: &str,
        _arrows_for_filler: bool,
    ) -> io::Result<RenderOutcome> {
        self.sender.send_frame(fb.pixels())?;
        Ok(RenderOutcome::default())
    }
}

impl Drop for RemoteClientRenderer {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        let _ = self.rt.block_on(http_request(
            &self.cfg,
            self.tls_connector.as_ref(),
            Method::POST,
            "/api/v1/stream/stop",
            Some(&self.session_id),
            Some(r#"{"blank":true}"#.into()),
        ));
        let _ = self.rt.block_on(http_request(
            &self.cfg,
            self.tls_connector.as_ref(),
            Method::DELETE,
            "/api/v1/session",
            Some(&self.session_id),
            None,
        ));
        let _ = self.heartbeat_handle.take();
        let _ = self.sse_handle.take();
    }
}

async fn http_request(
    cfg: &RemoteClientConfig,
    tls: Option<&TlsConnector>,
    method: Method,
    path: &str,
    session_id: Option<&str>,
    body: Option<String>,
) -> io::Result<(StatusCode, String)> {
    let addr = format!("{}:{}", cfg.host, cfg.http_port);
    let tcp = TcpStream::connect(&addr).await?;
    let host_header = format!("{}:{}", cfg.host, cfg.http_port);

    let mut req_builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, host_header);
    if let Some(sid) = session_id {
        req_builder = req_builder.header("x-session-id", sid);
    }
    if let Some(ref tok) = cfg.api_token {
        req_builder = req_builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    let body_bytes = if let Some(b) = body {
        req_builder = req_builder.header(header::CONTENT_TYPE, "application/json");
        Bytes::from(b)
    } else {
        Bytes::new()
    };
    let req = req_builder
        .body(Full::new(body_bytes))
        .map_err(|e| io::Error::other(e.to_string()))?;

    let resp = if let Some(connector) = tls {
        let server_name = ServerName::try_from(cfg.host.clone())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("server name: {e}")))?;
        let tls_stream = connector.connect(server_name, tcp).await?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls_stream))
            .await
            .map_err(|e| io::Error::other(e.to_string()))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        sender
            .send_request(req)
            .await
            .map_err(|e| io::Error::other(e.to_string()))?
    } else {
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
            .await
            .map_err(|e| io::Error::other(e.to_string()))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        sender
            .send_request(req)
            .await
            .map_err(|e| io::Error::other(e.to_string()))?
    };

    let status = resp.status();
    let collected = resp
        .into_body()
        .collect()
        .await
        .map_err(|e| io::Error::other(e.to_string()))?;
    let text = String::from_utf8_lossy(&collected.to_bytes()).into_owned();
    Ok((status, text))
}

async fn listen_sse(
    cfg: &RemoteClientConfig,
    tls: Option<&TlsConnector>,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    let addr = format!("{}:{}", cfg.host, cfg.http_port);
    let tcp = TcpStream::connect(&addr).await?;
    let mut req_builder = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/telemetry")
        .header(header::HOST, format!("{}:{}", cfg.host, cfg.http_port))
        .header(header::ACCEPT, "text/event-stream");
    if let Some(ref tok) = cfg.api_token {
        req_builder = req_builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    let req = req_builder
        .body(Full::new(Bytes::new()))
        .map_err(|e| io::Error::other(e.to_string()))?;

    let mut body = if let Some(connector) = tls {
        let server_name = ServerName::try_from(cfg.host.clone())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("server name: {e}")))?;
        let tls_stream = connector.connect(server_name, tcp).await?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls_stream))
            .await
            .map_err(|e| io::Error::other(e.to_string()))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        sender
            .send_request(req)
            .await
            .map_err(|e| io::Error::other(e.to_string()))?
            .into_body()
    } else {
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
            .await
            .map_err(|e| io::Error::other(e.to_string()))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        sender
            .send_request(req)
            .await
            .map_err(|e| io::Error::other(e.to_string()))?
            .into_body()
    };

    let mut last_status = String::from("ok");
    while !stop.load(Ordering::Relaxed) {
        let Some(frame) = body.frame().await else {
            break;
        };
        let Ok(frame) = frame else { break };
        if let Some(data) = frame.data_ref() {
            let text = String::from_utf8_lossy(data);
            for line in text.lines() {
                if let Some(json_str) = line.strip_prefix("data:") {
                    if let Ok(v) = serde_json::from_str::<Value>(json_str.trim()) {
                        if let Some(st) = v["status"].as_str() {
                            if st != last_status {
                                let overrun = v["dropped_overrun"].as_u64().unwrap_or(0);
                                let underrun = v["underruns"].as_u64().unwrap_or(0);
                                let depth = v["queue_depth"].as_u64().unwrap_or(0);
                                let cap = v["buffer_capacity"].as_u64().unwrap_or(0);
                                let fps = v["measured_fps"].as_f64().unwrap_or(0.0);
                                let rx_frames = v["rx_frames"].as_u64().unwrap_or(0);
                                let rendered = v["rendered_frames"].as_u64().unwrap_or(0);
                                if st == "ok" {
                                    tracing::info!(
                                        status = st,
                                        queue = %format!("{depth}/{cap}"),
                                        overrun,
                                        underrun,
                                        rx_frames,
                                        rendered,
                                        fps = format_args!("{fps:.1}"),
                                        "remote telemetry status changed"
                                    );
                                } else {
                                    tracing::warn!(
                                        status = st,
                                        queue = %format!("{depth}/{cap}"),
                                        overrun,
                                        underrun,
                                        rx_frames,
                                        rendered,
                                        fps = format_args!("{fps:.1}"),
                                        "remote telemetry status changed"
                                    );
                                }
                                last_status = st.to_owned();
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
