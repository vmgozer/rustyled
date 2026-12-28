#![cfg(feature = "remote")]

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::http::{header, Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use rpi5_quad_spi_leds::framebuffer::{MatrixConfig, Rgb};
use rpi5_quad_spi_leds::protocol::{
    ControlSecurity, ControllerMode, DdpSecurity, AEAD_KEY_LEN, AEAD_NONCE_PREFIX_LEN,
};
use rpi5_quad_spi_leds::remote::api::{
    build_control_router, build_metrics_router, build_mtls_client_config,
    build_mtls_server_config, AppState,
};
use rpi5_quad_spi_leds::remote::ddp::{encode_frame_packets, run_ddp_receiver, AeadSession, DdpReceiverState};
use rpi5_quad_spi_leds::remote::telemetry::TelemetryHub;
use rpi5_quad_spi_leds::remote::RemoteServerConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::RootCertStore;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::watch;
use tokio_rustls::{TlsAcceptor, TlsConnector};

fn temp_certs() -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("rustyled-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let status = std::process::Command::new("./scripts/gen-certs.sh")
        .arg(&dir)
        .status()
        .expect("run scripts/gen-certs.sh");
    assert!(status.success(), "gen-certs.sh failed");
    (
        dir.clone(),
        dir.join("ca.crt"),
        dir.join("server.crt"),
        dir.join("server.key"),
        dir.join("client.crt"),
        dir.join("client.key"),
    )
}

async fn mtls_req(
    connector: &TlsConnector,
    port: u16,
    method: Method,
    path: &str,
    session_id: Option<&str>,
    body: Option<&str>,
) -> (StatusCode, String) {
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let sname = ServerName::try_from("localhost".to_owned()).unwrap();
    let tls = connector.connect(sname, tcp).await.unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("localhost:{port}"));
    if let Some(sid) = session_id {
        b = b.header("x-session-id", sid);
    }
    let bytes = if let Some(s) = body {
        b = b.header(header::CONTENT_TYPE, "application/json");
        Bytes::from(s.to_owned())
    } else {
        Bytes::new()
    };
    let resp = sender.send_request(b.body(Full::new(bytes)).unwrap()).await.unwrap();
    let status = resp.status();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn mtls_aead_control_plane_e2e() {
    let (cert_dir, ca_crt, srv_crt, srv_key, cli_crt, cli_key) = temp_certs();

    let matrix = MatrixConfig {
        width: 10,
        height: 2,
        num_channels: 1,
        leds_per_channel: 20,
        target_fps: 50,
        ..MatrixConfig::default()
    };
    let mut server_cfg = RemoteServerConfig::default_for_backend(true, 48, 4632, 62);
    server_cfg.control_security = ControlSecurity::Mtls;
    server_cfg.ddp_security = DdpSecurity::Aead;
    server_cfg.start_in_maintenance = true;
    server_cfg.features.raw_clips = false; // test 501 gate

    let telemetry = Arc::new(TelemetryHub::new(
        ControllerMode::Maintenance,
        false,
        3,
        62,
        4632,
        48,
    ));
    let ddp_state = Arc::new(Mutex::new(DdpReceiverState {
        ddp_security: DdpSecurity::Aead,
        active_aead: None,
        has_active_session: false,
        loss_policy: server_cfg.loss_policy,
        reset_seq_requested: false,
    }));
    let state = Arc::new(AppState::new(
        matrix.clone(),
        server_cfg,
        Arc::clone(&telemetry),
        Arc::clone(&ddp_state),
    ));

    let tls_srv = TlsAcceptor::from(build_mtls_server_config(&srv_crt, &srv_key, &ca_crt).unwrap());
    let tls_cli = TlsConnector::from(build_mtls_client_config(&cli_crt, &cli_key, &ca_crt).unwrap());

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    // Start mTLS control server
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_port = listener.local_addr().unwrap().port();
    let router = build_control_router(Arc::clone(&state));
    let mut rx_s = shutdown_rx.clone();
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                _ = rx_s.changed() => break,
                r = listener.accept() => r.unwrap(),
            };
            let acc = tls_srv.clone();
            let r = router.clone();
            tokio::spawn(async move {
                if let Ok(stream) = acc.accept(accepted.0).await {
                    let svc = hyper_util::service::TowerToHyperService::new(r);
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                }
            });
        }
    });

    // Start Prometheus metrics endpoint
    let metrics_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let metrics_port = metrics_listener.local_addr().unwrap().port();
    let m_router = build_metrics_router(Arc::clone(&state));
    let mut rx_m = shutdown_rx.clone();
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                _ = rx_m.changed() => break,
                r = metrics_listener.accept() => r.unwrap(),
            };
            let r = m_router.clone();
            tokio::spawn(async move {
                let svc = hyper_util::service::TowerToHyperService::new(r);
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(accepted.0), svc)
                    .await;
            });
        }
    });

    // Start DDP UDP receiver
    let udp_rx = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let ddp_port = udp_rx.local_addr().unwrap().port();
    let received_frames = Arc::new(Mutex::new(Vec::<Vec<Rgb>>::new()));
    let rf_cb = Arc::clone(&received_frames);
    tokio::spawn(run_ddp_receiver(
        udp_rx,
        matrix.logical_pixels(),
        Arc::clone(&ddp_state),
        Arc::clone(&telemetry),
        move |frame, _| {
            rf_cb.lock().unwrap().push(frame);
        },
        shutdown_rx.clone(),
    ));

    // 1. Uncertified TLS client must be rejected by mTLS server
    let mut roots = RootCertStore::empty();
    for item in CertificateDer::pem_file_iter(&ca_crt).unwrap() {
        roots.add(item.unwrap()).unwrap();
    }
    let no_cert_cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let no_cert_conn = TlsConnector::from(Arc::new(no_cert_cfg));
    let tcp = TcpStream::connect(("127.0.0.1", http_port)).await.unwrap();
    let sname = ServerName::try_from("localhost".to_owned()).unwrap();
    // Server may reject during handshake or immediately on first read with CertificateRequired alert.
    if let Ok(mut tls_stream) = no_cert_conn.connect(sname, tcp).await {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let _ = tls_stream
            .write_all(b"GET /api/v1/capabilities HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await;
        let mut buf = [0u8; 64];
        let res = tls_stream.read(&mut buf).await;
        assert!(res.is_err() || res.unwrap() == 0, "uncertified client must not get HTTP response");
    }

    // 2. Capabilities + OpenAPI 3.1
    let (st, body) = mtls_req(&tls_cli, http_port, Method::GET, "/api/v1/capabilities", None, None).await;
    assert_eq!(st, StatusCode::OK);
    let caps: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(caps["security"]["control"]["mode"], "mtls");
    assert_eq!(caps["security"]["data"]["mode"], "aead");
    assert_eq!(caps["enabled_features"]["raw_clips"], false);
    assert_eq!(caps["max_brightness"], 48);

    let (st, oa_body) = mtls_req(&tls_cli, http_port, Method::GET, "/api/v1/openapi.json", None, None).await;
    assert_eq!(st, StatusCode::OK);
    let oa: Value = serde_json::from_str(&oa_body).unwrap();
    assert!(oa["paths"]["/api/v1/capabilities"].is_object());

    // 3. 501 Not Implemented for disabled raw_clips feature
    let (st, err_body) = mtls_req(
        &tls_cli,
        http_port,
        Method::POST,
        "/api/v1/playlists",
        None,
        Some(r#"{"name":"c","kind":"raw_clip","rgb_bytes_b64":"AAAA"}"#),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_IMPLEMENTED);
    assert!(err_body.contains("raw_clips"));

    // 4. Acquire exclusive session + 409 Conflict + GET never leaks key
    let (st, sess_body) = mtls_req(
        &tls_cli,
        http_port,
        Method::POST,
        "/api/v1/session",
        None,
        Some(r#"{"client_name":"e2e"}"#),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sess: Value = serde_json::from_str(&sess_body).unwrap();
    let sid = sess["session_id"].as_str().unwrap().to_owned();

    let (st, _) = mtls_req(
        &tls_cli,
        http_port,
        Method::POST,
        "/api/v1/session",
        None,
        Some(r#"{"client_name":"other"}"#),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    let (st, sess_get) = mtls_req(&tls_cli, http_port, Method::GET, "/api/v1/session", None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(!sess_get.contains("session_key_b64"));

    // 5. PUT /api/v1/config rejects unsafe brightness / FPS with 422
    let (st, _) = mtls_req(
        &tls_cli,
        http_port,
        Method::PUT,
        "/api/v1/config",
        Some(&sid),
        Some(r#"{"target_fps":999,"brightness":255,"buffer_depth":3,"loss_policy":"apply-partial","pixel_format":"rgb24","idle_timeout_secs":5.0,"idle_action":"blank","idle_hold_secs":10.0}"#),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // 6. Maintenance interlock returns 423 Locked on stream/start
    let (st, _) = mtls_req(&tls_cli, http_port, Method::POST, "/api/v1/stream/start", Some(&sid), None).await;
    assert_eq!(st, StatusCode::LOCKED);

    // Disable maintenance -> stream/start succeeds
    let (st, _) = mtls_req(&tls_cli, http_port, Method::POST, "/api/v1/admin/maintenance/disable", None, None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = mtls_req(&tls_cli, http_port, Method::POST, "/api/v1/stream/start", Some(&sid), None).await;
    assert_eq!(st, StatusCode::OK);

    // 7. Send AEAD-sealed DDP frame + tampered packet
    let key: [u8; AEAD_KEY_LEN] = B64
        .decode(sess["session_key_b64"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let prefix: [u8; AEAD_NONCE_PREFIX_LEN] = B64
        .decode(sess["nonce_prefix_b64"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let tag: [u8; 4] = B64
        .decode(sess["session_tag_b64"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let aead = AeadSession::from_parts(key, prefix, tag);
    let pixels = vec![Rgb::new(12, 34, 56); 20];
    let mut ctr = 1u64;
    let pkts = encode_frame_packets(&pixels, 1, Some(&aead), &mut ctr).unwrap();

    let udp_tx = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    // Send valid plain DDP packet -> must be REJECTED while ddp_security=aead
    let plain_pkts = encode_frame_packets(&pixels, 1, None, &mut ctr).unwrap();
    udp_tx.send_to(&plain_pkts[0], ("127.0.0.1", ddp_port)).await.unwrap();
    // Send valid AEAD packet -> must be ACCEPTED
    udp_tx.send_to(&pkts[0], ("127.0.0.1", ddp_port)).await.unwrap();

    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert_eq!(received_frames.lock().unwrap().len(), 1);
    assert_eq!(received_frames.lock().unwrap()[0], pixels);

    // 8. Prometheus /metrics reports accepted + rejected auth counters
    let tcp_m = TcpStream::connect(("127.0.0.1", metrics_port)).await.unwrap();
    let (mut m_sender, m_conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp_m))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = m_conn.await;
    });
    let m_req = Request::builder()
        .method(Method::GET)
        .uri("/metrics")
        .header(header::HOST, "127.0.0.1")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let m_resp = m_sender.send_request(m_req).await.unwrap();
    assert_eq!(m_resp.status(), StatusCode::OK);
    let m_text = String::from_utf8_lossy(&m_resp.into_body().collect().await.unwrap().to_bytes()).into_owned();
    assert!(m_text.contains("rustyled_rx_frames_total 1"));
    assert!(m_text.contains("rustyled_rejected_auth_packets_total 1"));

    // 9. Renew & release session
    let (st, _) = mtls_req(&tls_cli, http_port, Method::POST, "/api/v1/session/renew", Some(&sid), None).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = mtls_req(&tls_cli, http_port, Method::DELETE, "/api/v1/session", Some(&sid), None).await;
    assert_eq!(st, StatusCode::OK);

    let _ = shutdown_tx.send(true);
    let _ = std::fs::remove_dir_all(&cert_dir);
}
