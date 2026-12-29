//! Server-Sent Events live log streaming (SPEC-08 Section 3).
//!
//! `GET /apps/:name/logs/stream` tails `journalctl --user -u hostctl-svc-<name>`
//! using an explicit argument array (CONST-10). While the stream is open the
//! idle watchdog is paused via [`AppState::begin_sse`].

use std::convert::Infallible;
use std::process::Stdio;

use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_stream::wrappers::ReceiverStream;

use crate::core::errors::HostctlError;
use crate::manifest::validate_name;
use crate::security::session::Session;
use crate::web::handlers::error_page;
use crate::web::state::AppState;

pub async fn logs_stream(
    State(state): State<AppState>,
    Extension(_session): Extension<Session>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    if let Err(err) = validate_name(&name) {
        return error_page(StatusCode::BAD_REQUEST, &err.to_string());
    }
    let root = state.root();
    let exists = root.join("@statics").join(&name).join("app.json").is_file()
        || root.join("@web-services").join(&name).join("app.json").is_file();
    if !exists {
        return error_page(
            StatusCode::NOT_FOUND,
            &format!("App '{}' not found", name),
        );
    }

    let guard = state.begin_sse();
    let unit = format!("hostctl-svc-{}.service", name);
    let mut child = match tokio::process::Command::new("journalctl")
        .args(["--user", "-u", &unit, "-f", "-n", "100", "-o", "cat"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            // Guard drops at return; stream never opened.
            drop(guard);
            return error_page(
                StatusCode::BAD_GATEWAY,
                &format!("Failed to start journalctl: {}", err),
            );
        }
    };
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill().await;
            drop(guard);
            return error_page(StatusCode::BAD_GATEWAY, "journalctl produced no stdout");
        }
    };

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(64);
    let app_state = state.clone();
    tokio::spawn(async move {
        // Moving `guard` here keeps active_sse_streams incremented for the
        // lifetime of the stream and releases it when the task ends.
        let _guard = guard;
        let mut lines = BufReader::new(stdout).lines();
        loop {
            tokio::select! {
                line = lines.next_line() => {
                    match line {
                        Ok(Some(text)) => {
                            app_state.touch();
                            let event = Event::default().data(text);
                            if tx.send(Ok(event)).await.is_err() {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(_) => break,
                    }
                }
                _ = tx.closed() => break,
            }
        }
        let _ = child.kill().await;
        let _ = child.wait().await;
    });

    let stream = ReceiverStream::new(rx);
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// Convenience used by tests/other modules to map SSE setup failures.
#[allow(dead_code)]
pub(crate) fn sse_not_found(name: &str) -> HostctlError {
    HostctlError::not_found(format!("App '{}' not found", name))
}
