//! The gateway-facing supervisor: worker lifecycle, HTTP forwarding, event
//! tickets and the WebSocket event relay.

use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Request, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde_json::json;
use tokio::net::{UnixListener, UnixStream};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message as WorkerMessage;
use tower_http::services::{ServeDir, ServeFile};
use uuid::Uuid;

use crate::http::{health, json_error};
use crate::util::{private_dir, shutdown_signal, state_dir};

const UI_PLACEHOLDER: &str = r#"<!doctype html>
<html lang="zh">
<meta charset="utf-8">
<title>Skykeep for fnOS</title>
<body>
<h1>Skykeep for fnOS</h1>
<p>UI placeholder running. The web interface is not wired in yet.</p>
</body>
</html>"#;

struct Worker {
    child: Child,
}

struct Supervisor {
    state_dir: PathBuf,
    workers: Mutex<HashMap<u32, Worker>>,
    tickets: Mutex<HashMap<String, EventTicket>>,
}

struct EventTicket {
    uid: u32,
    expires: Instant,
}

impl Supervisor {
    fn new(state_dir: PathBuf) -> Self {
        Self {
            state_dir,
            workers: Mutex::new(HashMap::new()),
            tickets: Mutex::new(HashMap::new()),
        }
    }

    fn worker_socket(&self, uid: u32) -> PathBuf {
        self.state_dir
            .join("run")
            .join(format!("worker-{uid}.sock"))
    }

    async fn ensure_worker(&self, uid: u32) -> Result<PathBuf> {
        let socket = self.worker_socket(uid);
        let mut workers = self.workers.lock().await;

        if let Some(worker) = workers.get_mut(&uid) {
            if worker.child.try_wait()?.is_none() {
                return Ok(socket);
            }
            workers.remove(&uid);
        }

        let _ = std::fs::remove_file(&socket);
        let uid_text = uid.to_string();
        let state_text = self
            .state_dir
            .to_str()
            .ok_or_else(|| anyhow!("TRIM_PKGVAR is not valid UTF-8"))?
            .to_owned();
        let child = Command::new(env::current_exe().context("cannot find own executable")?)
            .args(["--worker", "--uid", &uid_text, "--state-dir", &state_text])
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("cannot start worker for user {uid}"))?;

        workers.insert(uid, Worker { child });
        let spawned = workers.get_mut(&uid).expect("worker just inserted");
        let ready = wait_for_socket(&socket, &mut spawned.child, Duration::from_secs(5)).await;
        if let Err(error) = ready {
            workers.remove(&uid);
            return Err(error);
        }
        Ok(socket)
    }

    async fn issue_ticket(&self, uid: u32) -> String {
        let now = Instant::now();
        let mut tickets = self.tickets.lock().await;
        tickets.retain(|_, ticket| ticket.expires > now);
        let token = Uuid::new_v4().to_string();
        tickets.insert(
            token.clone(),
            EventTicket {
                uid,
                expires: now + Duration::from_secs(30),
            },
        );
        token
    }

    async fn consume_ticket(&self, token: &str) -> Option<u32> {
        let now = Instant::now();
        let mut tickets = self.tickets.lock().await;
        tickets.retain(|_, ticket| ticket.expires > now);
        tickets.remove(token).map(|ticket| ticket.uid)
    }

    async fn shutdown(&self) {
        let mut workers = self.workers.lock().await;
        for (uid, mut worker) in workers.drain() {
            let _ = worker.child.kill().await;
            let _ = worker.child.wait().await;
            let _ = std::fs::remove_file(self.worker_socket(uid));
        }
    }
}

async fn wait_for_socket(socket: &Path, child: &mut Child, limit: Duration) -> Result<()> {
    let started = tokio::time::Instant::now();
    loop {
        if UnixStream::connect(socket).await.is_ok() {
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            return Err(anyhow!(
                "worker exited before its socket was ready: {status}"
            ));
        }
        if started.elapsed() >= limit {
            return Err(anyhow!(
                "worker socket {} was not ready within {} seconds",
                socket.display(),
                limit.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub(crate) async fn run_supervisor() -> Result<()> {
    let state_dir = state_dir()?;
    let gateway_socket = gateway_socket()?;
    private_dir(&state_dir)?;
    private_dir(&state_dir.join("run"))?;
    remove_stale_worker_sockets(&state_dir);
    if let Some(parent) = gateway_socket.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot make {}", parent.display()))?;
    }
    let _ = std::fs::remove_file(&gateway_socket);

    let state = Arc::new(Supervisor::new(state_dir));
    let listener = UnixListener::bind(&gateway_socket)
        .with_context(|| format!("cannot listen on {}", gateway_socket.display()))?;
    eprintln!(
        "skykeep-fnos supervisor listening on {}",
        gateway_socket.display()
    );

    let mut app = Router::new()
        .route("/healthz", get(health))
        .route("/app/skykeep/api/events/ticket", post(event_ticket))
        .route("/app/skykeep/api/events", get(events_upgrade))
        .route("/app/skykeep/api", any(proxy))
        .route("/app/skykeep/api/{*rest}", any(proxy));
    if let Some(web_dir) = web_dir().filter(|dir| dir.join("index.html").is_file()) {
        let index = web_dir.join("index.html");
        // `fallback` keeps ServeFile's 200; `not_found_service` would force a 404 on
        // every SPA route even though the index page is what it returned.
        let files = ServeDir::new(web_dir).fallback(ServeFile::new(index));
        app = app.nest_service("/app/skykeep", files);
    } else {
        app = app
            .route("/app/skykeep", get(ui_placeholder))
            .route("/app/skykeep/", get(ui_placeholder))
            .route("/app/skykeep/{*rest}", get(ui_placeholder));
    }
    let app = app.with_state(state.clone());

    let served = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await;
    state.shutdown().await;
    let _ = std::fs::remove_file(&gateway_socket);
    served.context("supervisor stopped with an error")?;
    Ok(())
}

/// Remove worker sockets left by a supervisor that died without a clean stop.
/// A socket that still accepts a connection belongs to a live worker and is left alone.
fn remove_stale_worker_sockets(state_dir: &Path) {
    let run = state_dir.join("run");
    let Ok(entries) = std::fs::read_dir(&run) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("worker-") || !name.ends_with(".sock") {
            continue;
        }
        let path = entry.path();
        if std::os::unix::net::UnixStream::connect(&path).is_err() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn gateway_socket() -> Result<PathBuf> {
    if let Some(path) = env::var_os("SKYKEEP_GATEWAY_SOCKET") {
        return Ok(PathBuf::from(path));
    }
    let target = env::var_os("TRIM_APPDEST")
        .ok_or_else(|| anyhow!("TRIM_APPDEST (or SKYKEEP_GATEWAY_SOCKET) is not set"))?;
    Ok(PathBuf::from(target).join("app.sock"))
}

fn web_dir() -> Option<PathBuf> {
    if let Some(path) = env::var_os("SKYKEEP_WEB_DIR") {
        return Some(PathBuf::from(path));
    }
    env::var_os("TRIM_APPDEST").map(|target| PathBuf::from(target).join("ui").join("www"))
}

async fn ui_placeholder() -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/html; charset=utf-8")
        .body(Body::from(UI_PLACEHOLDER))
        .expect("static UI response")
}

fn authorized_uid(headers: &HeaderMap) -> Result<u32, (StatusCode, &'static str)> {
    let uid = headers
        .get("x-trim-userid")
        .and_then(|value| value.to_str().ok())
        .ok_or((StatusCode::UNAUTHORIZED, "missing X-Trim-Userid"))?
        .parse::<u32>()
        .map_err(|_| (StatusCode::BAD_REQUEST, "invalid X-Trim-Userid"))?;
    if uid == 0 {
        return Err((StatusCode::BAD_REQUEST, "invalid X-Trim-Userid"));
    }
    let admin = headers
        .get("x-trim-isadmin")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("true"));
    if !admin {
        return Err((
            StatusCode::FORBIDDEN,
            "Skykeep on fnOS is administrator-only for now",
        ));
    }
    Ok(uid)
}

async fn proxy(State(state): State<Arc<Supervisor>>, request: Request<Body>) -> Response<Body> {
    let uid = match authorized_uid(request.headers()) {
        Ok(uid) => uid,
        Err((status, message)) => return json_error(status, message),
    };
    let socket = match state.ensure_worker(uid).await {
        Ok(socket) => socket,
        Err(error) => {
            eprintln!("skykeep-fnos: worker {uid} failed: {error:#}");
            return json_error(StatusCode::BAD_GATEWAY, "worker could not be started");
        }
    };
    match forward(&socket, request).await {
        Ok(response) => response,
        Err(error) => {
            eprintln!("skykeep-fnos: forwarding to worker {uid} failed: {error:#}");
            json_error(StatusCode::BAD_GATEWAY, "worker did not answer")
        }
    }
}

#[derive(Deserialize)]
struct EventTicketQuery {
    ticket: String,
}

async fn event_ticket(State(state): State<Arc<Supervisor>>, headers: HeaderMap) -> Response<Body> {
    let uid = match authorized_uid(&headers) {
        Ok(uid) => uid,
        Err((status, message)) => return json_error(status, message),
    };
    let ticket = state.issue_ticket(uid).await;
    Json(json!({ "ticket": ticket })).into_response()
}

async fn events_upgrade(
    State(state): State<Arc<Supervisor>>,
    Query(query): Query<EventTicketQuery>,
    ws: WebSocketUpgrade,
) -> Response<Body> {
    let uid = match state.consume_ticket(&query.ticket).await {
        Some(uid) => uid,
        None => return json_error(StatusCode::UNAUTHORIZED, "invalid or expired event ticket"),
    };
    let socket = match state.ensure_worker(uid).await {
        Ok(socket) => socket,
        Err(error) => {
            eprintln!("skykeep-fnos: worker {uid} failed: {error:#}");
            return json_error(StatusCode::BAD_GATEWAY, "worker could not be started");
        }
    };
    ws.on_upgrade(move |browser| async move {
        if let Err(error) = relay_events(browser, &socket).await {
            eprintln!("skykeep-fnos: event stream for user {uid} ended: {error:#}");
        }
    })
    .into_response()
}

async fn relay_events(browser: WebSocket, socket: &Path) -> Result<()> {
    let stream = UnixStream::connect(socket)
        .await
        .with_context(|| format!("cannot connect to {}", socket.display()))?;
    let (worker, _response) =
        tokio_tungstenite::client_async("ws://localhost/app/skykeep/api/events", stream)
            .await
            .context("worker event WebSocket handshake failed")?;
    let (mut browser_tx, mut browser_rx) = browser.split();
    let (_worker_tx, mut worker_rx) = worker.split();

    loop {
        tokio::select! {
            message = worker_rx.next() => match message {
                Some(Ok(WorkerMessage::Text(text))) => {
                    if browser_tx.send(Message::Text(text.as_str().into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(WorkerMessage::Close(_))) | None => break,
                Some(Ok(_)) => {}
                Some(Err(_)) => break,
            },
            message = browser_rx.next() => match message {
                None | Some(Err(_)) => break,
                Some(Ok(Message::Close(_))) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    let _ = browser_tx.close().await;
    Ok(())
}

async fn forward(socket: &Path, request: Request<Body>) -> Result<Response<Body>> {
    let stream = UnixStream::connect(socket)
        .await
        .with_context(|| format!("cannot connect to {}", socket.display()))?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .context("HTTP handshake with worker failed")?;
    tokio::spawn(async move {
        if let Err(error) = connection.await {
            eprintln!("skykeep-fnos: worker connection ended: {error}");
        }
    });
    let response = sender
        .send_request(request)
        .await
        .context("worker did not answer")?;
    let (parts, body) = response.into_parts();
    Ok(Response::from_parts(parts, Body::new(body)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(uid: Option<&str>, admin: Option<&str>) -> HeaderMap {
        let mut out = HeaderMap::new();
        if let Some(uid) = uid {
            out.insert("x-trim-userid", HeaderValue::from_str(uid).unwrap());
        }
        if let Some(admin) = admin {
            out.insert("x-trim-isadmin", HeaderValue::from_str(admin).unwrap());
        }
        out
    }

    #[test]
    fn an_admin_uid_is_accepted() {
        assert_eq!(
            authorized_uid(&headers(Some("1000"), Some("true"))).unwrap(),
            1000
        );
    }

    #[test]
    fn missing_or_non_admin_identity_is_refused() {
        assert_eq!(
            authorized_uid(&headers(None, Some("true"))).unwrap_err().0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            authorized_uid(&headers(Some("1000"), Some("false")))
                .unwrap_err()
                .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            authorized_uid(&headers(Some("not-a-number"), Some("true")))
                .unwrap_err()
                .0,
            StatusCode::BAD_REQUEST
        );
    }
}
