//! The per-user worker: its session, library and event stream.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::IntoResponse;
use axum::routing::{any, get};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use quince_auth::{Client, Endpoints, Store};
use quince_core::Library;
use serde_json::{json, Value};
use tokio::net::UnixListener;
use tokio::sync::{broadcast, Mutex};

use crate::commands::api;
use crate::http::health;
use crate::sync::claim_library;
use crate::util::{arg_value, private_dir, shutdown_signal};

pub(crate) struct WorkerState {
    pub(crate) client: Mutex<Client>,
    pub(crate) library: Mutex<Library>,
    events: broadcast::Sender<Value>,
}

pub(crate) async fn run_worker(args: &[String]) -> Result<()> {
    let uid: u32 = arg_value(args, "--uid")?
        .parse()
        .context("--uid must be a number")?;
    let state_dir = PathBuf::from(arg_value(args, "--state-dir")?);
    let socket = state_dir.join("run").join(format!("worker-{uid}.sock"));

    private_dir(&state_dir)?;
    private_dir(&state_dir.join("run"))?;
    let user_dir = state_dir.join("users").join(uid.to_string());
    private_dir(&user_dir)?;
    let store = Store::file(&user_dir).context("cannot open the session store")?;
    let client = Client::with(&user_dir, Endpoints::default(), store)
        .map_err(|error| anyhow!("cannot open the Apple session for user {uid}: {error}"))?;
    let mut library = Library::open(&user_dir)
        .map_err(|error| anyhow!("cannot open the library for user {uid}: {error}"))?;
    if let Some(dsid) = client.session().dsid.as_deref() {
        claim_library(&mut library, dsid)
            .map_err(|error| anyhow!("cannot claim the library for user {uid}: {error}"))?;
    }
    let (events, _) = broadcast::channel(64);
    let state = Arc::new(WorkerState {
        client: Mutex::new(client),
        library: Mutex::new(library),
        events,
    });
    let _ = std::fs::remove_file(&socket);

    let listener = UnixListener::bind(&socket)
        .with_context(|| format!("cannot listen on {}", socket.display()))?;
    eprintln!(
        "skykeep-fnos worker {uid} listening on {}",
        socket.display()
    );

    let app = Router::new()
        .route("/healthz", get(health))
        .route("/app/skykeep/api/events", get(event_ws))
        .route("/app/skykeep/api", any(api))
        .route("/app/skykeep/api/{*rest}", any(api))
        .with_state(state);
    let served = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await;
    let _ = std::fs::remove_file(&socket);
    served.context("worker stopped with an error")?;
    Ok(())
}

impl WorkerState {
    pub(crate) fn emit(&self, event: &str, payload: Value) {
        let _ = self
            .events
            .send(json!({ "event": event, "payload": payload }));
    }
}

async fn event_ws(
    ws: WebSocketUpgrade,
    State(state): State<Arc<WorkerState>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| events_connection(socket, state))
}

async fn events_connection(socket: WebSocket, state: Arc<WorkerState>) {
    let (mut sender, mut incoming) = socket.split();
    let mut events = state.events.subscribe();
    let mut keepalive = tokio::time::interval(Duration::from_secs(20));
    keepalive.tick().await;

    loop {
        tokio::select! {
            _ = keepalive.tick() => {
                let ping = json!({ "event": "quince://ping", "payload": null }).to_string();
                if sender.send(Message::Text(ping.into())).await.is_err() {
                    break;
                }
            }
            event = events.recv() => match event {
                Ok(event) => {
                    if sender.send(Message::Text(event.to_string().into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            message = incoming.next() => match message {
                None | Some(Err(_)) => break,
                Some(Ok(Message::Close(_))) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    let _ = sender.close().await;
}
