//! End-to-end HTTP tests for the Phase 5 Web UI, auth/CSRF, tokens, SSE
//! activity guards and idle watchdog (SPEC-08, SPEC-09).

use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use http_body_util::BodyExt;
use tempfile::TempDir;
use tower::ServiceExt;

use hostctl::core::config::{
    AppConfig, AppType, HostConfig, StaticAppManifest, WebServiceManifest, WwwRedirect,
    MANIFEST_SCHEMA_VERSION,
};
use hostctl::core::errors::Result as HostctlResult;
use hostctl::core::fs::write_atomic;
use hostctl::core::lock::acquire_exclusive_lock;
use hostctl::database::credentials::{
    save_credential, save_metadata, DatabasesMetadata, ProvisionedDatabase,
};
use hostctl::mail::MailRuntime;
use hostctl::manifest::{DatabaseEngine, NetworkManifest};
use hostctl::routing::caddy::MockCaddyCli;
use hostctl::runtime::{MockContainerRuntimeCli, MockSystemdUserCli};
use hostctl::security::auth::set_password;
use hostctl::security::tokens::create_token as create_deploy_token;
use hostctl::web::state::AppState;
use hostctl::web::{router, spawn_idle_watchdog};

struct Harness {
    temp: TempDir,
    root: PathBuf,
    state: AppState,
    app: Router,
}

fn setup_root(root: &std::path::Path) {
    for dir in [
        "@config/auth",
        "@config/generated",
        "@runtime/locks",
        "@statics",
        "@web-services",
        "@networks",
        "@data/backups/postgres",
        "@data/backups/mariadb",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let config = HostConfig::default();
    fs::write(
        root.join("@config/host.json"),
        serde_json::to_vec_pretty(&config).unwrap(),
    )
    .unwrap();
}

impl Harness {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().to_path_buf();
        setup_root(&root);
        set_password(&root, "admin", "correct-horse-battery").unwrap();
        let config = HostConfig::default();
        let state = AppState::new(root.clone(), &config).unwrap();
        let app = router(state.clone());
        Self {
            temp,
            root,
            state,
            app,
        }
    }

    fn new_uninitialized() -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().to_path_buf();
        setup_root(&root);
        let config = HostConfig::default();
        let state = AppState::new(root.clone(), &config).unwrap();
        let app = router(state.clone());
        Self {
            temp,
            root,
            state,
            app,
        }
    }

    async fn send(&self, req: Request<Body>) -> Response {
        self.app.clone().oneshot(req).await.unwrap()
    }

    async fn login(&self) -> String {
        let req = form_request(
            "POST",
            "/login",
            "username=admin&password=correct-horse-battery",
            &[],
        );
        let resp = self.send(req).await;
        assert_eq!(resp.status(), StatusCode::SEE_OTHER);
        extract_session_cookie(&resp).expect("login sets session cookie")
    }
}

fn form_request(method: &str, uri: &str, body: &str, extra_headers: &[(&str, &str)]) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let mut req = builder.body(Body::from(body.to_string())).unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::from((
        [127, 0, 0, 1],
        50000,
    ))));
    req
}

fn get_request(uri: &str, headers: &[(&str, &str)]) -> Request<Body> {
    let mut builder = Request::builder().method("GET").uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    builder.body(Body::empty()).unwrap()
}

fn extract_cookie(resp: &Response, name: &str) -> Option<String> {
    for value in resp.headers().get_all(header::SET_COOKIE) {
        let Ok(raw) = value.to_str() else { continue };
        let prefix = format!("{}=", name);
        if let Some(rest) = raw.strip_prefix(&prefix) {
            let val = rest.split(';').next()?.to_string();
            if !val.is_empty() {
                return Some(format!("{}={}", name, val));
            }
        }
    }
    None
}

fn extract_setup_csrf(html: &str) -> String {
    let marker = "name=\"_csrf\" value=\"";
    let start = html.find(marker).expect("setup csrf input present") + marker.len();
    let end = html[start..].find('"').unwrap() + start;
    html[start..end].to_string()
}

fn extract_session_cookie(resp: &Response) -> Option<String> {
    for value in resp.headers().get_all(header::SET_COOKIE) {
        let raw = value.to_str().ok()?;
        if let Some(rest) = raw.strip_prefix("hostctl_session=") {
            let token = rest.split(';').next()?.to_string();
            if !token.is_empty() {
                return Some(format!("hostctl_session={}", token));
            }
        }
    }
    None
}

async fn body_string(resp: Response) -> String {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}

async fn body_bytes(resp: Response) -> Vec<u8> {
    resp.into_body().collect().await.unwrap().to_bytes().to_vec()
}

fn extract_csrf(html: &str) -> String {
    let marker = "data-csrf=\"";
    let start = html.find(marker).expect("data-csrf present") + marker.len();
    let end = html[start..].find('"').unwrap() + start;
    html[start..end].to_string()
}

fn write_static_app(root: &std::path::Path, name: &str, domain: &str) {
    let manifest = StaticAppManifest {
        base: AppConfig {
            schema_version: MANIFEST_SCHEMA_VERSION,
            name: name.to_string(),
            app_type: AppType::Static,
            enabled: true,
        },
        domains: vec![domain.to_string()],
        www_redirect: WwwRedirect::None,
        root: ".".to_string(),
        index: "index.html".to_string(),
        spa: false,
        compression: true,
        headers: HashMap::new(),
        subpaths: Vec::new(),
    };
    let dir = root.join("@statics").join(name);
    fs::create_dir_all(&dir).unwrap();
    write_atomic(
        &dir.join("app.json"),
        &serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
}

fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

fn gzip_tar_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut builder = tar::Builder::new(encoder);
    for (name, data) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, *name, *data).unwrap();
    }
    let encoder = builder.into_inner().unwrap();
    encoder.finish().unwrap()
}

fn multipart_request(
    uri: &str,
    headers: &[(&str, &str)],
    filename: &str,
    data: &[u8],
    csrf: Option<&str>,
) -> Request<Body> {
    let boundary = "----hostctltestboundary";
    let mut body = Vec::new();
    if let Some(token) = csrf {
        body.extend_from_slice(
            format!(
                "--{}\r\nContent-Disposition: form-data; name=\"_csrf\"\r\n\r\n{}\r\n",
                boundary, token
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\nContent-Type: application/zip\r\n\r\n",
            boundary, filename
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{}--\r\n", boundary).as_bytes());

    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={}", boundary),
        );
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    builder.body(Body::from(body)).unwrap()
}

fn multipart_bundle_request(
    uri: &str,
    headers: &[(&str, &str)],
    filename: &str,
    data: &[u8],
    fields: &[(&str, &str)],
) -> Request<Body> {
    let boundary = "----hostctlbundleboundary";
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                boundary, name, value
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{}\r\nContent-Disposition: form-data; name=\"bundle\"; filename=\"{}\"\r\nContent-Type: application/gzip\r\n\r\n",
            boundary, filename
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{}--\r\n", boundary).as_bytes());

    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={}", boundary),
        );
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    builder.body(Body::from(body)).unwrap()
}

fn json_request(uri: &str, headers: &[(&str, &str)], body: &str) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

fn write_service_app(root: &std::path::Path, name: &str, image: &str) {
    let manifest = serde_json::json!({
        "schemaVersion": 1,
        "name": name,
        "type": "service",
        "enabled": true,
        "domains": ["api.example.com"],
        "image": image,
        "internalPort": 3000,
        "protocol": "http",
        "websocket": false,
        "compression": true,
        "headers": {},
        "networks": [{ "name": "public-web", "alias": name }],
        "health": {
            "path": "/health",
            "intervalSecs": 30,
            "timeoutSecs": 5,
            "startupTimeoutSecs": 90
        },
        "resources": { "memory": "192m", "cpus": 0.5 },
        "publishHostPort": false,
        "publishBind": "127.0.0.1",
        "envFile": "deployment.env"
    });
    let dir = root.join("@web-services").join(name);
    fs::create_dir_all(&dir).unwrap();
    write_atomic(
        &dir.join("app.json"),
        &serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
}

#[tokio::test]
async fn unauthenticated_requests_redirect_or_401_and_headers_are_strict() {
    let h = Harness::new();

    let resp = h.send(get_request("/", &[])).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(location, "/login");
    let csp = resp
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(csp.contains("script-src 'self'"));
    assert!(!csp.contains("unsafe-eval"));
    assert_eq!(
        resp.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(resp.headers().get("x-frame-options").unwrap(), "DENY");

    let resp = h.send(get_request("/api/v1/status", &[])).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let resp = h.send(get_request("/api/v1/health", &[])).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    assert!(body.contains("\"status\""));

    // Hashed asset URLs are immutable and unhashed/wrong hashes 404.
    let urls = hostctl::web::assets::asset_urls();
    let resp = h.send(get_request(&urls.css, &[])).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CACHE_CONTROL).unwrap(),
        hostctl::web::assets::IMMUTABLE_CACHE
    );
    assert!(!body_bytes(resp).await.is_empty());

    let resp = h.send(get_request(&urls.logo, &[])).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/svg+xml"
    );
    let logo = body_string(resp).await;
    assert!(logo.contains("<svg"));

    let resp = h
        .send(get_request("/assets/0000000000000000/app.css", &[]))
        .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn login_sets_cookie_and_csrf_is_enforced_for_mutations() {
    let h = Harness::new();

    let resp = h
        .send(form_request(
            "POST",
            "/login",
            "username=admin&password=wrong-password",
            &[],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let req = form_request(
        "POST",
        "/login",
        "username=admin&password=correct-horse-battery",
        &[("x-forwarded-proto", "https")],
    );
    let resp = h.send(req).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        resp.headers().get(header::LOCATION).unwrap().to_str().unwrap(),
        "/"
    );
    let set_cookie = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .find(|v| v.starts_with("hostctl_session="))
        .unwrap();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));
    assert!(set_cookie.contains("Path=/"));
    assert!(set_cookie.contains("Secure"), "X-Forwarded-Proto https adds Secure");

    let cookie = h.login().await;
    let cookie_header = format!("cookie={}", cookie);
    let resp = h.send(get_request("/", &[("cookie", &cookie)])).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("Dashboard"));
    let csrf = extract_csrf(&html);

    // Missing CSRF token is rejected for session-authenticated mutations.
    let resp = h
        .send(form_request(
            "POST",
            "/networks",
            "name=edge&driver=bridge",
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(!h.root.join("@networks/edge.json").exists());

    // Wrong CSRF token is also rejected.
    let resp = h
        .send(form_request(
            "POST",
            "/networks",
            "name=edge&driver=bridge&_csrf=wrong",
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Header token passes.
    let resp = h
        .send(form_request(
            "POST",
            "/networks",
            "name=edge&driver=bridge",
            &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert!(h.root.join("@networks/edge.json").is_file());

    // Form `_csrf` token passes as well.
    let resp = h
        .send(form_request(
            "POST",
            "/networks",
            &format!("name=backend&driver=bridge&internal=true&_csrf={}", csrf),
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert!(h.root.join("@networks/backend.json").is_file());

    let _ = cookie_header;
}

#[tokio::test]
async fn login_rate_limit_returns_429_with_retry_after() {
    let h = Harness::new();
    for _ in 0..5 {
        let resp = h
            .send(form_request(
                "POST",
                "/login",
                "username=admin&password=wrong-password",
                &[("x-forwarded-for", "203.0.113.9")],
            ))
            .await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }
    let resp = h
        .send(form_request(
            "POST",
            "/login",
            "username=admin&password=correct-horse-battery",
            &[("x-forwarded-for", "203.0.113.9")],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry_after = resp
        .headers()
        .get(header::RETRY_AFTER)
        .expect("Retry-After header")
        .to_str()
        .unwrap()
        .to_string();
    assert!(retry_after.parse::<u64>().unwrap() >= 1);
}

#[tokio::test]
async fn idle_watchdog_triggers_and_active_sse_blocks_shutdown() {
    let h = Harness::new();
    let state = h.state.clone();

    // Active SSE stream pauses the idle watchdog.
    let sse_guard = state.begin_sse();
    state.inner.last_activity_ms.store(0, Ordering::SeqCst);
    let mut shutdown_rx = state.subscribe_shutdown();
    let handle = spawn_idle_watchdog(state.clone(), 1, Duration::from_millis(20)).unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(state.active_sse_streams() >= 1);
    assert!(!*shutdown_rx.borrow(), "SSE stream must block idle shutdown");

    // Releasing the SSE stream lets the watchdog shut the server down.
    drop(sse_guard);
    state.inner.last_activity_ms.store(0, Ordering::SeqCst);
    let changed = tokio::time::timeout(Duration::from_secs(2), shutdown_rx.changed()).await;
    assert!(changed.is_ok(), "watchdog should trigger shutdown");
    assert!(*shutdown_rx.borrow());
    let _ = handle.await;

    // Timeout 0 disables the watchdog.
    assert!(spawn_idle_watchdog(state, 0, Duration::from_millis(20)).is_none());
}

#[tokio::test]
async fn server_exits_after_idle_timeout_but_sse_guard_holds_it_open() {
    let h = Harness::new();
    let state = h.state.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
    drop(listener);

    let server_state = state.clone();
    let handle = tokio::spawn(async move {
        hostctl::web::serve_with_poll(
            server_state,
            Some(addr),
            1,
            Duration::from_millis(50),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;

    // An open SSE stream pauses the idle watchdog past the 1s timeout.
    let sse_guard = state.begin_sse();
    tokio::time::sleep(Duration::from_millis(1400)).await;
    assert!(
        !handle.is_finished(),
        "active SSE stream must block idle shutdown"
    );

    // Once the stream closes, the server exits cleanly after the idle timeout.
    drop(sse_guard);
    let result = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("server should exit after idle timeout")
        .unwrap();
    assert!(result.is_ok(), "idle shutdown exits successfully: {:?}", result.err());
}

#[test]
fn candidate_public_ui_domain_collision_is_rejected_before_save() {
    let h = Harness::new();
    write_static_app(&h.root, "panel-app", "panel.example.com");
    let mut candidate = HostConfig::default();
    candidate.ui.public_exposure.enabled = true;
    candidate.ui.public_exposure.domain = Some("panel.example.com".to_string());
    let err = hostctl::web::sync::validate_config_conflicts(&h.root, &candidate)
        .expect_err("colliding public UI domain must be rejected");
    assert!(err.to_string().contains("panel.example.com"));

    candidate.ui.public_exposure.domain = Some("panel.other.example".to_string());
    hostctl::web::sync::validate_config_conflicts(&h.root, &candidate).unwrap();
}

#[tokio::test]
async fn env_editor_masks_values_and_reveals_single_key() {
    let h = Harness::new();
    write_static_app(&h.root, "site", "site.example.com");
    let env_path = h.root.join("@statics/site/deployment.env");
    fs::write(&env_path, "SECRET_TOKEN=supersecret\nPUBLIC_NAME=hello\n").unwrap();

    let cookie = h.login().await;
    let resp = h.send(get_request("/apps/site/env", &[("cookie", &cookie)])).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("SECRET_TOKEN"));
    assert!(html.contains("PUBLIC_NAME"));
    assert!(!html.contains("supersecret"), "values must be masked in HTML");
    assert!(!html.contains("hello"), "values must be masked in HTML");
    let csrf = extract_csrf(&html);

    let resp = h
        .send(get_request(
            "/apps/site/env?reveal=SECRET_TOKEN",
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    assert!(body.contains("supersecret"));
    assert!(!body.contains("PUBLIC_NAME"));

    let resp = h
        .send(form_request(
            "PUT",
            "/apps/site/env",
            &format!("_csrf={}&env:SECRET_TOKEN=rotated-value", csrf),
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let content = fs::read_to_string(&env_path).unwrap();
    assert!(content.contains("SECRET_TOKEN=rotated-value"));
    assert!(content.contains("PUBLIC_NAME=hello"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&env_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[tokio::test]
async fn scoped_token_deploy_is_403_and_wildcard_token_deploys_archive() {
    let h = Harness::new();
    write_static_app(&h.root, "site", "site.example.com");

    let (app_only, app_only_token) =
        create_deploy_token(&h.root, "scoped", vec!["app".to_string()]).unwrap();
    let _ = app_only;
    let resp = h
        .send(multipart_request(
            "/api/v1/deploy/site",
            &[("authorization", &format!("Bearer {}", app_only_token))],
            "site.zip",
            &zip_with(&[("index.html", b"<h1>scoped</h1>")]),
            None,
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Invalid bearer token -> 401.
    let resp = h
        .send(multipart_request(
            "/api/v1/deploy/site",
            &[("authorization", "Bearer hctl_invalid")],
            "site.zip",
            &zip_with(&[("index.html", b"<h1>x</h1>")]),
            None,
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Wildcard token deploys without CSRF.
    let (_, wildcard_token) =
        create_deploy_token(&h.root, "ci", vec!["*".to_string()]).unwrap();
    let resp = h
        .send(multipart_request(
            "/api/v1/deploy/site",
            &[("authorization", &format!("Bearer {}", wildcard_token))],
            "site.zip",
            &zip_with(&[("index.html", b"<h1>deployed</h1>")]),
            None,
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK, "deploy should succeed");
    let body = body_string(resp).await;
    assert!(body.contains("\"release\""));
    assert!(h.root.join("@statics/site/releases").is_dir());
    let current = h.root.join("@statics/site/current/index.html");
    assert!(current.is_file());
    assert_eq!(
        fs::read_to_string(current).unwrap(),
        "<h1>deployed</h1>"
    );
}

#[tokio::test]
async fn archive_slip_upload_is_rejected_without_escaping() {
    let h = Harness::new();
    write_static_app(&h.root, "site", "site.example.com");
    let (_, wildcard_token) =
        create_deploy_token(&h.root, "ci", vec!["*".to_string()]).unwrap();

    let resp = h
        .send(multipart_request(
            "/api/v1/deploy/site",
            &[("authorization", &format!("Bearer {}", wildcard_token))],
            "evil.zip",
            &zip_with(&[("../escape.txt", b"pwned")]),
            None,
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let releases = h.root.join("@statics/site/releases");
    let has_release = fs::read_dir(&releases)
        .map(|entries| entries.filter_map(|e| e.ok()).any(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            !name.starts_with('.')
        }))
        .unwrap_or(false);
    assert!(!has_release, "slip archive must not create a release");
    assert!(!h.root.join("@statics/site/current").exists());
    assert!(!h.temp.path().join("escape.txt").exists());
}

#[tokio::test]
async fn api_sync_requires_session_and_returns_summary() {
    let h = Harness::new();
    let resp = h.send(form_request("POST", "/api/v1/sync", "", &[])).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let cookie = h.login().await;
    let html = body_string(h.send(get_request("/", &[("cookie", &cookie)])).await).await;
    let csrf = extract_csrf(&html);

    let resp = h
        .send(form_request(
            "POST",
            "/api/v1/sync",
            "",
            &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    assert!(body.contains("\"routesStaged\":true"));
}

#[tokio::test]
async fn scoped_api_token_for_other_app_is_403() {
    let h = Harness::new();
    write_static_app(&h.root, "site", "site.example.com");
    let (_, token) = create_deploy_token(
        &h.root,
        "other-only",
        vec!["app".into(), "api".into(), "app:other".into()],
    )
    .unwrap();
    let resp = h
        .send(multipart_bundle_request(
            "/api/v1/deploy/site",
            &[("authorization", &format!("Bearer {}", token))],
            "site.zip",
            &zip_with(&[("index.html", b"<h1>nope</h1>")]),
            &[],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(!h.root.join("@statics/site/current").exists());
}

#[tokio::test]
async fn deploy_api_returns_409_when_host_lock_is_held() {
    let h = Harness::new();
    write_static_app(&h.root, "site", "site.example.com");
    let (_, token) = create_deploy_token(&h.root, "ci", vec!["*".into()]).unwrap();

    let guard = acquire_exclusive_lock(&h.root, 0).unwrap();
    let resp = h
        .send(multipart_bundle_request(
            "/api/v1/deploy/site",
            &[("authorization", &format!("Bearer {}", token))],
            "site.zip",
            &zip_with(&[("index.html", b"<h1>busy</h1>")]),
            &[("release", "abc1234")],
        ))
        .await;
    drop(guard);
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body = body_string(resp).await;
    assert!(body.contains("Lock contention") || body.contains("lock"));
    assert!(!h.root.join("@statics/site/current").exists());
}

#[tokio::test]
async fn multipart_bundle_release_deploy_and_rollback() {
    let h = Harness::new();
    write_static_app(&h.root, "site", "site.example.com");
    let (_, token) = create_deploy_token(&h.root, "ci", vec!["*".into()]).unwrap();
    let auth = format!("Bearer {}", token);

    // SPEC-10 curl fields: `bundle=@...` and `release=<sha>`.
    let resp = h
        .send(multipart_bundle_request(
            "/api/v1/deploy/site",
            &[("authorization", &auth)],
            "site.tar.gz",
            &gzip_tar_with(&[("index.html", b"<h1>first</h1>")]),
            &[("release", "8f3a1c2")],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    assert!(body.contains("8f3a1c2"), "release id echoes hint: {}", body);
    assert_eq!(
        fs::read_to_string(h.root.join("@statics/site/current/index.html")).unwrap(),
        "<h1>first</h1>"
    );

    let resp = h
        .send(multipart_bundle_request(
            "/api/v1/deploy/site",
            &[("authorization", &auth)],
            "site.tar.gz",
            &gzip_tar_with(&[("index.html", b"<h1>second</h1>")]),
            &[("release", "9b4d2e6")],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        fs::read_to_string(h.root.join("@statics/site/current/index.html")).unwrap(),
        "<h1>second</h1>"
    );

    // Roll back through the session UI route with CSRF.
    let cookie = h.login().await;
    let html = body_string(h.send(get_request("/", &[("cookie", &cookie)])).await).await;
    let csrf = extract_csrf(&html);
    let resp = h
        .send(form_request(
            "POST",
            "/apps/site/rollback",
            &format!("_csrf={}", csrf),
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        fs::read_to_string(h.root.join("@statics/site/current/index.html")).unwrap(),
        "<h1>first</h1>"
    );

    // Audit log records both token and session actions without token material.
    let audit_log = fs::read_to_string(h.root.join("@runtime/audit.log")).unwrap();
    assert!(audit_log.contains("\"action\":\"deploy\""));
    assert!(audit_log.contains("\"outcome\":\"ok\""));
    assert!(audit_log.contains("\"action\":\"app.rollback\""));
    assert!(!audit_log.contains(&token));
}

#[tokio::test]
async fn service_json_deploy_updates_manifest_unit_and_audits_without_secrets() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    setup_root(&root);
    set_password(&root, "admin", "correct-horse-battery").unwrap();
    write_service_app(&root, "api", "ghcr.io/acme/project-api:production");
    let systemd_dir = temp.path().join("systemd-user");

    let config = HostConfig::default();
    let state = AppState::new(root.clone(), &config)
        .unwrap()
        .with_service_cli(
            Box::new(MockContainerRuntimeCli::new()),
            Box::new(MockSystemdUserCli::new()),
            systemd_dir.clone(),
        );
    let app = router(state);
    let (_, token) = create_deploy_token(&root, "ci-api", vec!["*".into()]).unwrap();
    let req = json_request(
        "/api/v1/deploy/api",
        &[("authorization", &format!("Bearer {}", token))],
        r#"{"tag":"8f3a1c2"}"#,
    );
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    assert!(body.contains("ghcr.io/acme/project-api:8f3a1c2"));
    assert!(body.contains("\"healthy\":true"));

    let manifest = fs::read_to_string(root.join("@web-services/api/app.json")).unwrap();
    assert!(manifest.contains("ghcr.io/acme/project-api:8f3a1c2"));
    let unit = fs::read_to_string(systemd_dir.join("hostctl-svc-api.service")).unwrap();
    assert!(unit.contains("# Managed by hostctl - DO NOT EDIT"));
    assert!(unit.contains("ghcr.io/acme/project-api:8f3a1c2"));
    let history = fs::read_to_string(root.join("@web-services/api/releases.json")).unwrap();
    assert!(history.contains("ghcr.io/acme/project-api:8f3a1c2"));
    assert!(history.contains("\"status\": \"healthy\""));

    let audit_log = fs::read_to_string(root.join("@runtime/audit.log")).unwrap();
    assert!(audit_log.contains("\"action\":\"deploy\""));
    assert!(audit_log.contains("\"actor\":\"token:ci-api\""));
    assert!(audit_log.contains("\"outcome\":\"ok\""));
    assert!(!audit_log.contains(&token), "audit log must never contain token");
    assert!(!audit_log.contains("correct-horse-battery"));

    // Invalid/traversal image tags are rejected before any deploy.
    let req = json_request(
        "/api/v1/deploy/api",
        &[("authorization", &format!("Bearer {}", token))],
        r#"{"tag":"../bad"}"#,
    );
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn first_run_setup_creates_admin_and_is_disabled_after() {
    let h = Harness::new_uninitialized();

    // Login page points at /setup and there are no users yet.
    let resp = h.send(get_request("/login", &[])).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("/setup"));

    // GET /setup issues a CSRF cookie + hidden token.
    let resp = h.send(get_request("/setup", &[])).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let setup_cookie = extract_cookie(&resp, "hostctl_setup_csrf").expect("setup csrf cookie");
    let html = body_string(resp).await;
    assert!(html.contains("first-run setup"));
    let csrf = extract_setup_csrf(&html);

    // Missing/mismatched CSRF is rejected.
    let resp = h
        .send(form_request(
            "POST",
            "/setup",
            "username=admin&password=super-secret-1&confirm=super-secret-1",
            &[("cookie", &setup_cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(!h.root.join("@config/auth/users.json").exists());

    // Mismatched confirmation is rejected.
    let resp = h
        .send(form_request(
            "POST",
            "/setup",
            &format!(
                "username=admin&password=super-secret-1&confirm=other-secret-1&_csrf={}",
                csrf
            ),
            &[("cookie", &setup_cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(!h.root.join("@config/auth/users.json").exists());

    // Valid submission creates the admin, starts a session, and redirects home.
    let resp = h
        .send(form_request(
            "POST",
            "/setup",
            &format!(
                "username=admin&password=super-secret-1&confirm=super-secret-1&_csrf={}",
                csrf
            ),
            &[("cookie", &setup_cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        resp.headers().get(header::LOCATION).unwrap().to_str().unwrap(),
        "/"
    );
    let session = extract_session_cookie(&resp).expect("setup starts session");
    assert!(h.root.join("@config/auth/users.json").is_file());
    let resp = h.send(get_request("/", &[("cookie", &session)])).await;
    assert_eq!(resp.status(), StatusCode::OK);

    // The setup page is permanently disabled once a user exists.
    let resp = h.send(get_request("/setup", &[])).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        resp.headers().get(header::LOCATION).unwrap().to_str().unwrap(),
        "/login"
    );
    let resp = h
        .send(form_request(
            "POST",
            "/setup",
            &format!(
                "username=other&password=super-secret-2&confirm=super-secret-2&_csrf={}",
                csrf
            ),
            &[("cookie", &setup_cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let users = fs::read_to_string(h.root.join("@config/auth/users.json")).unwrap();
    assert!(users.contains("\"admin\""));
    assert!(!users.contains("\"other\""));
}

#[tokio::test]
async fn settings_setup_saves_env_mapping_and_masks_secrets() {
    let h = Harness::new();
    let cookie = h.login().await;
    let resp = h.send(get_request("/settings", &[("cookie", &cookie)])).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    for label in [
        "HOSTCTL_PANEL_URL",
        "HOSTCTL_DEPLOY_TOKEN",
        "HOSTCTL_SSH_HOST",
        "HOSTCTL_SSH_USER",
        "HOSTCTL_SSH_KEY",
        "HOSTCTL_USER",
        "HOSTCTL_ROOT",
        "HOSTCTL_RUNTIME",
        "VERSION",
        "RUST_LOG",
    ] {
        assert!(html.contains(label), "settings page should show {}", label);
    }
    let csrf = extract_csrf(&html);

    let token = "hctl_abcdefghijklmnopqrstuvwx_supersecretvalue";
    let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nsecretkeymaterial\n-----END OPENSSH PRIVATE KEY-----";
    let body = format!(
        "_csrf={}&acme_email=ops@example.com&setup_panel_url=https%3A%2F%2Fpanel.example.com&setup_deploy_token={}&setup_ssh_host=203.0.113.10&setup_ssh_user=deploy&setup_ssh_key={}&setup_hostctl_user=deploy&setup_hostctl_root=%2Fopt%2Fhost&setup_runtime=docker&setup_version=latest&setup_rust_log=hostctl%3Ddebug",
        csrf,
        url::form_urlencoded::byte_serialize(token.as_bytes()).collect::<String>(),
        url::form_urlencoded::byte_serialize(key.as_bytes()).collect::<String>(),
    );
    let resp = h
        .send(form_request(
            "POST",
            "/settings/setup",
            &body,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("Setup settings saved"));
    assert!(!html.contains("supersecretvalue"), "deploy token must be masked");
    assert!(!html.contains("secretkeymaterial"), "ssh key must be masked");
    assert!(html.contains("configured"));

    let stored = fs::read_to_string(h.root.join("@config/host.json")).unwrap();
    let config: HostConfig = serde_json::from_str(&stored).unwrap();
    assert_eq!(config.acme_email, "ops@example.com");
    assert_eq!(config.setup.panel_url, "https://panel.example.com");
    assert_eq!(config.setup.deploy_token, token);
    assert_eq!(config.setup.ssh_host, "203.0.113.10");
    assert_eq!(config.setup.ssh_key, key);
    assert_eq!(config.setup.rust_log, "hostctl=debug");
    assert_eq!(config.runtime.kind.as_str(), "docker");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(h.root.join("@config/host.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Blank secret fields keep the existing stored values.
    let body = format!(
        "_csrf={}&acme_email=ops@example.com&setup_panel_url=https%3A%2F%2Fpanel.example.com&setup_deploy_token=&setup_ssh_host=203.0.113.10&setup_ssh_user=deploy&setup_ssh_key=&setup_hostctl_user=deploy&setup_hostctl_root=%2Fopt%2Fhost&setup_runtime=podman&setup_version=v1.2.3&setup_rust_log=hostctl%3Dinfo",
        csrf
    );
    let resp = h
        .send(form_request(
            "POST",
            "/settings/setup",
            &body,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let stored = fs::read_to_string(h.root.join("@config/host.json")).unwrap();
    let config: HostConfig = serde_json::from_str(&stored).unwrap();
    assert_eq!(config.setup.deploy_token, token);
    assert_eq!(config.setup.ssh_key, key);
    assert_eq!(config.setup.version, "v1.2.3");
    assert_eq!(config.runtime.kind.as_str(), "podman");
}

fn form_body(pairs: &[(&str, &str)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

fn write_network_manifest(
    root: &std::path::Path,
    name: &str,
    internal: bool,
) {
    let dir = root.join("@networks");
    fs::create_dir_all(&dir).unwrap();
    let manifest = NetworkManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        name: name.to_string(),
        driver: "bridge".to_string(),
        internal,
        enabled: true,
    };
    let mut content = serde_json::to_vec_pretty(&manifest).unwrap();
    content.push(b'\n');
    write_atomic(&dir.join(format!("{}.json", name)), &content).unwrap();
}

fn write_extension_fixture(root: &std::path::Path, name: &str, enabled: bool) {
    let dir = root.join("@extensions").join(name);
    fs::create_dir_all(&dir).unwrap();
    let manifest = serde_json::json!({
        "schemaVersion": 1,
        "name": name,
        "version": "1.2.3",
        "description": "Test template",
        "enabled": enabled,
        "kind": "service-template",
        "service": {
            "image": "docker.io/example/app:1",
            "internalPort": 3000,
            "websocket": true,
            "networks": ["public-web"],
            "health": { "path": "/healthz" },
            "resources": { "memory": "128m", "cpus": 0.25 }
        }
    });
    write_atomic(
        &dir.join("extension.json"),
        &serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
}

struct RecordingMailRuntime {
    pulls: Arc<Mutex<Vec<String>>>,
    reloads: Arc<Mutex<usize>>,
    starts: Arc<Mutex<Vec<String>>>,
}

impl MailRuntime for RecordingMailRuntime {
    fn pull_image(&self, image: &str) -> HostctlResult<()> {
        self.pulls.lock().unwrap().push(image.to_string());
        Ok(())
    }

    fn daemon_reload(&self) -> HostctlResult<()> {
        *self.reloads.lock().unwrap() += 1;
        Ok(())
    }

    fn start_unit(&self, unit: &str) -> HostctlResult<()> {
        self.starts.lock().unwrap().push(unit.to_string());
        Ok(())
    }
}

#[tokio::test]
async fn app_manifest_generator_writes_full_static_and_service_manifests() {
    let h = Harness::new();
    let cookie = h.login().await;

    let resp = h
        .send(get_request("/apps/new", &[("cookie", &cookie)]))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    for field in [
        "New app manifest",
        "name=\"www_redirect\"",
        "name=\"subpaths\"",
        "name=\"websocket\"",
        "name=\"networks\"",
        "name=\"database_engine\"",
        "name=\"health_startup_timeout_secs\"",
        "name=\"publish_host_port\"",
        "name=\"env_file\"",
        "name=\"env\"",
    ] {
        assert!(html.contains(field), "manifest form missing {field}");
    }
    let csrf = extract_csrf(&html);

    // Provision the referenced networks through the UI network manifest
    // generator, then add a database engine manifest fixture.
    for (name, internal) in [("public-web", false), ("database", true)] {
        let mut pairs = vec![("_csrf", csrf.as_str()), ("name", name), ("driver", "bridge")];
        if internal {
            pairs.push(("internal", "true"));
        }
        let resp = h
            .send(form_request(
                "POST",
                "/networks",
                &form_body(&pairs),
                &[("cookie", &cookie)],
            ))
            .await;
        assert_eq!(resp.status(), StatusCode::SEE_OTHER, "create network {name}");
    }
    let db_dir = h.root.join("@infrastructure/databases/postgres");
    fs::create_dir_all(&db_dir).unwrap();
    let db_manifest = hostctl::database::postgres::default_manifest();
    let mut db_bytes = serde_json::to_vec_pretty(&db_manifest).unwrap();
    db_bytes.push(b'\n');
    write_atomic(&db_dir.join("app.json"), &db_bytes).unwrap();

    let service_body = form_body(&[
        ("_csrf", csrf.as_str()),
        ("app_type", "service"),
        ("name", "api"),
        ("enabled", "true"),
        ("domains", "api.example.com"),
        ("image", "docker.io/library/nginx:alpine"),
        ("internal_port", "8080"),
        ("websocket", "true"),
        ("compression", "true"),
        ("headers", "X-Frame-Options: DENY\nReferrer-Policy: no-referrer"),
        ("networks", "public-web=api\ndatabase"),
        ("database_engine", "postgres"),
        ("database_name", "api_db"),
        ("health_path", "/healthz"),
        ("health_interval_secs", "15"),
        ("health_timeout_secs", "3"),
        ("health_startup_timeout_secs", "120"),
        ("memory", "256m"),
        ("cpus", "0.75"),
        ("publish_host_port", "true"),
        ("publish_bind", "0.0.0.0"),
        ("env_file", "prod.env"),
        ("env", "SECRET_TOKEN=super-secret-value\nAPI_URL=https://example.test"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/apps",
            &service_body,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(location.starts_with("/apps/api?flash="), "location={location}");

    let manifest_text = fs::read_to_string(h.root.join("@web-services/api/app.json")).unwrap();
    assert!(
        !manifest_text.contains("super-secret-value"),
        "secret must not be written into app.json"
    );
    let manifest: WebServiceManifest = serde_json::from_str(&manifest_text).unwrap();
    assert_eq!(manifest.base.name, "api");
    assert!(manifest.base.enabled);
    assert_eq!(manifest.domains, vec!["api.example.com"]);
    assert_eq!(manifest.image, "docker.io/library/nginx:alpine");
    assert_eq!(manifest.internal_port, 8080);
    assert!(manifest.websocket);
    assert!(manifest.compression);
    assert_eq!(
        manifest.headers.get("X-Frame-Options").map(String::as_str),
        Some("DENY")
    );
    assert_eq!(
        manifest
            .headers
            .get("Referrer-Policy")
            .map(String::as_str),
        Some("no-referrer")
    );
    assert_eq!(manifest.networks.len(), 2);
    assert!(manifest
        .networks
        .iter()
        .any(|net| net.name == "public-web" && net.alias.as_deref() == Some("api")));
    assert!(manifest
        .networks
        .iter()
        .any(|net| net.name == "database" && net.alias.is_none()));
    let database = manifest.database.as_ref().expect("database config");
    assert_eq!(database.engine, DatabaseEngine::Postgres);
    assert_eq!(database.name, "api_db");
    let health = manifest.health.as_ref().expect("health config");
    assert_eq!(health.path, "/healthz");
    assert_eq!(health.interval_secs, 15);
    assert_eq!(health.timeout_secs, 3);
    assert_eq!(health.startup_timeout_secs, 120);
    let resources = manifest.resources.as_ref().expect("resources");
    assert_eq!(resources.memory, "256m");
    assert!((resources.cpus - 0.75).abs() < 0.001);
    assert!(manifest.publish_host_port);
    assert_eq!(manifest.publish_bind, "0.0.0.0");
    assert_eq!(manifest.env_file, "prod.env");

    let env_path = h.root.join("@web-services/api/prod.env");
    let env_content = fs::read_to_string(&env_path).unwrap();
    assert!(env_content.contains("SECRET_TOKEN=super-secret-value"));
    assert!(env_content.contains("API_URL=https://example.test"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&env_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let static_body = form_body(&[
        ("_csrf", csrf.as_str()),
        ("app_type", "static"),
        ("name", "site"),
        ("enabled", "true"),
        ("domains", "app.example.com"),
        ("root", "dist"),
        ("index", "home.html"),
        ("www_redirect", "to-apex"),
        ("spa", "true"),
        ("compression", "true"),
        ("headers", "X-Frame-Options: DENY"),
        ("subpaths", "/api=api,stripPrefix,websocket"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/apps",
            &static_body,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);

    let static_text = fs::read_to_string(h.root.join("@statics/site/app.json")).unwrap();
    let site: StaticAppManifest = serde_json::from_str(&static_text).unwrap();
    assert_eq!(site.base.name, "site");
    assert!(site.base.enabled);
    assert_eq!(site.domains, vec!["app.example.com"]);
    assert_eq!(site.www_redirect, WwwRedirect::ToApex);
    assert_eq!(site.root, "dist");
    assert_eq!(site.index, "home.html");
    assert!(site.spa);
    assert!(site.compression);
    assert_eq!(
        site.headers.get("X-Frame-Options").map(String::as_str),
        Some("DENY")
    );
    assert_eq!(site.subpaths.len(), 1);
    assert_eq!(site.subpaths[0].path, "/api");
    assert_eq!(site.subpaths[0].service, "api");
    assert!(site.subpaths[0].strip_prefix);
    assert!(site.subpaths[0].websocket);
    assert!(!h.root.join("@statics/site/deployment.env").exists());

    let registry = fs::read_to_string(h.root.join("@runtime/registry.json")).unwrap();
    assert!(registry.contains("\"site\""));
    assert!(registry.contains("\"api\""));
}

#[tokio::test]
async fn app_manifest_generator_validates_before_write_and_preserves_form_state() {
    let h = Harness::new();
    let cookie = h.login().await;
    let resp = h
        .send(get_request("/apps/new", &[("cookie", &cookie)]))
        .await;
    let html = body_string(resp).await;
    let csrf = extract_csrf(&html);

    let first = form_body(&[
        ("_csrf", csrf.as_str()),
        ("app_type", "static"),
        ("name", "site-one"),
        ("domains", "shared.example.com"),
        ("root", "."),
        ("index", "index.html"),
        ("www_redirect", "none"),
        ("compression", "true"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/apps",
            &first,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);

    // Duplicate domain conflict fails before creating the directory and never
    // echoes the submitted environment secret back into the form.
    let duplicate = form_body(&[
        ("_csrf", csrf.as_str()),
        ("app_type", "static"),
        ("name", "site-two"),
        ("domains", "shared.example.com"),
        ("root", "public"),
        ("index", "main.html"),
        ("www_redirect", "none"),
        ("compression", "true"),
        ("env", "SECRET=topsecret-value"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/apps",
            &duplicate,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let html = body_string(resp).await;
    assert!(!html.contains("topsecret-value"), "secret echoed in error page");
    assert!(html.contains("value=\"site-two\""));
    assert!(html.contains("value=\"public\""));
    assert!(html.contains("value=\"main.html\""));
    assert!(html.contains("name=\"env\""));
    assert!(!h.root.join("@statics/site-two").exists());

    // Malformed headers are rejected without writing.
    let bad_header = form_body(&[
        ("_csrf", csrf.as_str()),
        ("app_type", "static"),
        ("name", "site-three"),
        ("domains", "three.example.com"),
        ("root", "."),
        ("index", "index.html"),
        ("headers", "not-a-header"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/apps",
            &bad_header,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let html = body_string(resp).await;
    assert!(html.contains("Invalid header"));
    assert!(!h.root.join("@statics/site-three").exists());

    // Invalid env keys are rejected and their values are not echoed.
    let bad_env = form_body(&[
        ("_csrf", csrf.as_str()),
        ("app_type", "static"),
        ("name", "site-four"),
        ("domains", "four.example.com"),
        ("root", "."),
        ("index", "index.html"),
        ("env", "BAD-KEY=hidden-value"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/apps",
            &bad_env,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let html = body_string(resp).await;
    assert!(!html.contains("hidden-value"));
    assert!(!h.root.join("@statics/site-four").exists());

    // Subpath references are checked against existing services before write.
    let bad_subpath = form_body(&[
        ("_csrf", csrf.as_str()),
        ("app_type", "static"),
        ("name", "site-five"),
        ("domains", "five.example.com"),
        ("root", "."),
        ("index", "index.html"),
        ("subpaths", "/api=missing,stripPrefix"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/apps",
            &bad_subpath,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let html = body_string(resp).await;
    assert!(html.contains("unknown service"));
    assert!(!h.root.join("@statics/site-five").exists());
}

#[tokio::test]
async fn system_init_routes_validate_and_password_change_guards() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    setup_root(&root);
    set_password(&root, "admin", "correct-horse-battery").unwrap();
    let config = HostConfig::default();
    let caddy = Arc::new(MockCaddyCli::new());
    let units_dir = root.join("ui-units");
    let state = AppState::new(root.clone(), &config)
        .unwrap()
        .with_caddy_cli(caddy.clone())
        .with_systemd_user_dir(units_dir.clone());
    let app = router(state.clone());
    let h = Harness {
        temp,
        root,
        state,
        app,
    };
    let cookie = h.login().await;

    let resp = h
        .send(get_request("/system", &[("cookie", &cookie)]))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("Prerequisite checks"));
    assert!(html.contains("Initialization"));
    let csrf = extract_csrf(&html);

    // Already initialized without force -> 409.
    let resp = h
        .send(form_request(
            "POST",
            "/system/init",
            &form_body(&[("_csrf", csrf.as_str())]),
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // Forced init requires the typed confirmation.
    let resp = h
        .send(form_request(
            "POST",
            "/system/init",
            &form_body(&[
                ("_csrf", csrf.as_str()),
                ("force", "true"),
                ("confirm", "wrong"),
            ]),
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(!units_dir.join("hostctl-ui.service").exists());

    let resp = h
        .send(form_request(
            "POST",
            "/system/init",
            &form_body(&[
                ("_csrf", csrf.as_str()),
                ("force", "true"),
                ("confirm", "init"),
            ]),
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert!(units_dir.join("hostctl-ui.socket").is_file());
    assert!(units_dir.join("hostctl-ui.service").is_file());
    assert!(h.root.join("@config/Caddyfile").is_file());
    assert!(h.root.join("@networks/public-web.json").is_file());
    assert!(h.root.join("@networks/database.json").is_file());
    assert!(h.root.join("@networks/internal.json").is_file());

    // Validate-only runs Caddy validation on staging and never reloads.
    let resp = h
        .send(form_request(
            "POST",
            "/routes/validate",
            "",
            &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("Routes validation succeeded"));
    assert_eq!(caddy.validate_calls().len(), 1);
    assert_eq!(caddy.reload_call_count(), 0);

    caddy.fail_next_validations(1);
    let resp = h
        .send(form_request(
            "POST",
            "/routes/validate",
            "",
            &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    let html = body_string(resp).await;
    assert!(html.contains("mock caddy validate failure"));
    assert_eq!(caddy.validate_calls().len(), 2);
    assert_eq!(caddy.reload_call_count(), 0);

    // Password change requires the current password and confirmation.
    let new_secret = "new-admin-secret-123";
    let resp = h
        .send(form_request(
            "POST",
            "/settings/password",
            &form_body(&[
                ("_csrf", csrf.as_str()),
                ("current_password", "wrong-current"),
                ("new_password", new_secret),
                ("confirm_password", new_secret),
            ]),
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let html = body_string(resp).await;
    assert!(!html.contains(new_secret), "new password echoed in HTML");

    let resp = h
        .send(form_request(
            "POST",
            "/settings/password",
            &form_body(&[
                ("_csrf", csrf.as_str()),
                ("current_password", "correct-horse-battery"),
                ("new_password", new_secret),
                ("confirm_password", "different-secret-456"),
            ]),
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let resp = h
        .send(form_request(
            "POST",
            "/settings/password",
            &form_body(&[
                ("_csrf", csrf.as_str()),
                ("current_password", "correct-horse-battery"),
                ("new_password", new_secret),
                ("confirm_password", new_secret),
            ]),
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);

    let resp = h
        .send(form_request(
            "POST",
            "/login",
            "username=admin&password=correct-horse-battery",
            &[],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let resp = h
        .send(form_request(
            "POST",
            "/login",
            &form_body(&[
                ("username", "admin"),
                ("password", new_secret),
            ]),
            &[],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn mail_install_dry_run_confirmation_and_materialization() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    setup_root(&root);
    set_password(&root, "admin", "correct-horse-battery").unwrap();
    let pulls = Arc::new(Mutex::new(Vec::new()));
    let reloads = Arc::new(Mutex::new(0usize));
    let starts = Arc::new(Mutex::new(Vec::new()));
    let runtime = RecordingMailRuntime {
        pulls: pulls.clone(),
        reloads: reloads.clone(),
        starts: starts.clone(),
    };
    let config = HostConfig::default();
    let units_dir = root.join("mail-units");
    let state = AppState::new(root.clone(), &config)
        .unwrap()
        .with_mail_runtime(Box::new(runtime))
        .with_systemd_user_dir(units_dir.clone());
    let app = router(state.clone());
    let h = Harness {
        temp,
        root,
        state,
        app,
    };
    let cookie = h.login().await;
    let resp = h.send(get_request("/mail", &[("cookie", &cookie)])).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("Mail Servers"));
    let csrf = extract_csrf(&html);

    let manifest_path = h.root.join("@infrastructure/mail/uwu/app.json");
    let dry_body = form_body(&[
        ("_csrf", csrf.as_str()),
        ("name", "uwu"),
        ("hostname", "mail.example.com"),
        ("domains", "example.com"),
        ("tls_mode", "acme"),
        ("managesieve", "true"),
        ("dry_run", "true"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/mail/install",
            &dry_body,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(location.contains("/mail?flash="));
    assert!(location.contains("DRY"));
    assert!(!manifest_path.exists());
    assert!(!units_dir.join("hostctl-mail-uwu.service").exists());
    assert!(pulls.lock().unwrap().is_empty());
    assert!(starts.lock().unwrap().is_empty());
    assert_eq!(*reloads.lock().unwrap(), 0);

    let unconfirmed = form_body(&[
        ("_csrf", csrf.as_str()),
        ("name", "uwu"),
        ("hostname", "mail.example.com"),
        ("domains", "example.com"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/mail/install",
            &unconfirmed,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(body_string(resp).await.contains("confirm"));
    assert!(!manifest_path.exists());
    assert!(pulls.lock().unwrap().is_empty());

    let install_body = form_body(&[
        ("_csrf", csrf.as_str()),
        ("name", "uwu"),
        ("hostname", "mail.example.com"),
        ("domains", "example.com,two.example.com"),
        ("tls_mode", "acme"),
        ("managesieve", "true"),
        ("trusted_proxies", "127.0.0.1/32"),
        ("confirm", "install"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/mail/install",
            &install_body,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert!(manifest_path.is_file());
    let mail: hostctl::manifest::MailServerManifest =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(mail.base.name, "uwu");
    assert_eq!(mail.hostname, "mail.example.com");
    assert_eq!(mail.domains, vec!["example.com", "two.example.com"]);
    assert_eq!(mail.tls_mode, hostctl::manifest::MailTlsMode::Acme);
    assert!(mail.managesieve);
    assert_eq!(mail.trusted_proxies, vec!["127.0.0.1/32"]);
    let env_path = h.root.join("@infrastructure/mail/uwu/deployment.env");
    assert!(env_path.is_file());
    assert_eq!(fs::read(&env_path).unwrap(), b"");
    assert!(h.root.join("@infrastructure/mail/uwu/config.toml").is_file());
    assert!(units_dir.join("hostctl-mail-uwu.service").is_file());
    assert_eq!(pulls.lock().unwrap().len(), 1);
    assert_eq!(*reloads.lock().unwrap(), 1);
    assert_eq!(starts.lock().unwrap().len(), 1);

    let resp = h.send(get_request("/mail", &[("cookie", &cookie)])).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("mail.example.com"));
    assert!(html.contains("example.com"));
}

#[tokio::test]
async fn extension_apply_dry_run_materialization_and_database_connection_masking() {
    let h = Harness::new();
    write_network_manifest(&h.root, "public-web", false);
    write_extension_fixture(&h.root, "demo", true);
    let cookie = h.login().await;

    let resp = h
        .send(get_request("/extensions", &[("cookie", &cookie)]))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("Extensions"));
    assert!(html.contains("demo"));
    let csrf = extract_csrf(&html);

    let dry_body = form_body(&[
        ("_csrf", csrf.as_str()),
        ("extension", "demo"),
        ("name", "demo-dry"),
        ("domains", "demo.example.com"),
        ("dry_run", "true"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/extensions/apply",
            &dry_body,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert!(!h.root.join("@web-services/demo-dry").exists());

    let apply_body = form_body(&[
        ("_csrf", csrf.as_str()),
        ("extension", "demo"),
        ("name", "demo-app"),
        ("domains", "demo.example.com"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/extensions/apply",
            &apply_body,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let manifest_path = h.root.join("@web-services/demo-app/app.json");
    assert!(manifest_path.is_file());
    let manifest: WebServiceManifest =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest.base.name, "demo-app");
    assert_eq!(manifest.domains, vec!["demo.example.com"]);
    assert_eq!(manifest.image, "docker.io/example/app:1");
    assert_eq!(manifest.internal_port, 3000);
    assert!(manifest.websocket);
    let env_path = h.root.join("@web-services/demo-app/deployment.env");
    assert!(env_path.is_file());
    assert_eq!(fs::read(&env_path).unwrap(), b"");

    // Re-applying to an existing service name is rejected before writes.
    let resp = h
        .send(form_request(
            "POST",
            "/extensions/apply",
            &apply_body,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // Provisioned database credentials are masked in HTML and API by default
    // and revealed only on explicit request, always with no-store.
    let mut meta = DatabasesMetadata::default();
    meta.databases.insert(
        "api".to_string(),
        ProvisionedDatabase {
            engine: DatabaseEngine::Postgres,
            db_name: "api_db".to_string(),
            username: "api_user".to_string(),
            created_at: "2026-12-30T00:00:00Z".to_string(),
        },
    );
    save_metadata(&h.root, &meta).unwrap();
    save_credential(&h.root, "api", "s3cr3t-password").unwrap();

    let resp = h
        .send(get_request("/databases", &[("cookie", &cookie)]))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let html = body_string(resp).await;
    assert!(html.contains("api_db"));
    assert!(html.contains("********"));
    assert!(!html.contains("s3cr3t-password"));

    let resp = h
        .send(get_request(
            "/databases/connection/api",
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    let body = body_string(resp).await;
    assert!(body.contains("\"masked\":true"));
    assert!(body.contains("api_db"));
    assert!(!body.contains("s3cr3t-password"));

    let resp = h
        .send(get_request(
            "/databases/connection/api?reveal=1",
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    let body = body_string(resp).await;
    assert!(body.contains("\"masked\":false"));
    assert!(body.contains("s3cr3t-password"));

    let resp = h
        .send(get_request(
            "/databases/connection/missing",
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );

    let drop_body = form_body(&[
        ("_csrf", csrf.as_str()),
        ("app", "api"),
        ("engine", "postgres"),
        ("confirm", "wrong"),
    ]);
    let resp = h
        .send(form_request(
            "POST",
            "/databases/drop",
            &drop_body,
            &[("cookie", &cookie)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = body_string(resp).await;
    assert!(body.contains("confirmation") || body.contains("confirm"));
    assert!(!body.contains("s3cr3t-password"));
    assert!(h.root.join("@runtime/databases.json").is_file());
}

#[tokio::test]
#[serial_test::serial]
async fn bootstrap_admin_from_env_only_runs_when_no_user_exists() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    setup_root(root);
    std::env::remove_var("HOSTCTL_ADMIN_PASSWORD");
    std::env::remove_var("HOSTCTL_ADMIN_USER");
    assert_eq!(
        hostctl::web::handlers::auth::bootstrap_admin_from_env(root).unwrap(),
        None
    );

    std::env::set_var("HOSTCTL_ADMIN_USER", "rootadmin");
    std::env::set_var("HOSTCTL_ADMIN_PASSWORD", "bootstrap-secret-1");
    let created = hostctl::web::handlers::auth::bootstrap_admin_from_env(root).unwrap();
    assert_eq!(created.as_deref(), Some("rootadmin"));
    assert!(hostctl::security::auth::verify_user(root, "rootadmin", "bootstrap-secret-1").unwrap());
    // Subsequent call is a no-op once a user exists, even with a new password.
    std::env::set_var("HOSTCTL_ADMIN_PASSWORD", "another-secret-2");
    assert_eq!(
        hostctl::web::handlers::auth::bootstrap_admin_from_env(root).unwrap(),
        None
    );
    assert!(hostctl::security::auth::verify_user(root, "rootadmin", "bootstrap-secret-1").unwrap());
    std::env::remove_var("HOSTCTL_ADMIN_PASSWORD");
    std::env::remove_var("HOSTCTL_ADMIN_USER");
}
