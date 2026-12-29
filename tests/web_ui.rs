//! End-to-end HTTP tests for the Phase 5 Web UI, auth/CSRF, tokens, SSE
//! activity guards and idle watchdog (SPEC-08, SPEC-09).

use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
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
    AppConfig, AppType, HostConfig, StaticAppManifest, WwwRedirect, MANIFEST_SCHEMA_VERSION,
};
use hostctl::core::fs::write_atomic;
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
