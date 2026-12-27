//! The worker's command surface: authentication, accounting, Notes and sync
//! dispatch.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{Response, StatusCode};
use axum::Json;
use quince_auth::{Reopen, SignInOutcome};
use quince_core::Library;
use quince_sync::queue::ACCOUNT_KEY;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::http::{failed, json_error, json_response};
use crate::sync::{claim_if_session, serialized, sync_services, sync_status_report};
use crate::worker::WorkerState;

#[derive(Deserialize)]
pub(crate) struct Call {
    cmd: String,
    #[serde(default)]
    args: Value,
}

pub(crate) async fn api(
    State(state): State<Arc<WorkerState>>,
    Json(call): Json<Call>,
) -> Response<Body> {
    match dispatch(&state, &call.cmd, &call.args).await {
        Ok(value) => json_response(StatusCode::OK, value),
        Err((status, message)) => json_error(status, &message),
    }
}

async fn dispatch(
    state: &WorkerState,
    cmd: &str,
    args: &Value,
) -> Result<Value, (StatusCode, String)> {
    match cmd {
        "auth_status" => {
            let (has_stored_session, signed_in, not_kept, dsid) = {
                let client = state.client.lock().await;
                (
                    client.has_stored_session(),
                    client.session().webservices.is_some(),
                    client.unsaved().is_some(),
                    client.session().dsid.clone(),
                )
            };
            let library_ready = if has_stored_session {
                let library = state.library.lock().await;
                match (dsid.as_deref(), library.state(ACCOUNT_KEY).ok().flatten()) {
                    (Some(dsid), Some(owner)) => owner == quince_sync::queue::account_tag(dsid),
                    _ => false,
                }
            } else {
                false
            };
            Ok(json!({
                "hasStoredSession": has_stored_session,
                "signedIn": signed_in,
                "libraryReady": library_ready,
                "notKept": not_kept,
            }))
        }
        "auth_resume" => {
            let reopened = {
                let mut client = state.client.lock().await;
                client
                    .reopen()
                    .await
                    .map_err(|error| failed(error.to_string()))?
            };
            let name = match reopened {
                Reopen::Library => {
                    claim_if_session(state).await?;
                    "library"
                }
                Reopen::Code => "code",
                Reopen::SignIn => "signin",
            };
            Ok(json!(name))
        }
        "auth_sign_in" => {
            let apple_id = string_arg(args, "appleId")?;
            let password = string_arg(args, "password")?;
            let outcome = {
                let mut client = state.client.lock().await;
                client
                    .sign_in(apple_id, password)
                    .await
                    .map_err(|error| failed(error.to_string()))?
            };
            let name = match outcome {
                SignInOutcome::Complete => {
                    claim_if_session(state).await?;
                    "complete"
                }
                SignInOutcome::NeedsTwoFactor => "needs_two_factor",
            };
            Ok(json!(name))
        }
        "auth_submit_code" => {
            let code = string_arg(args, "code")?;
            {
                let mut client = state.client.lock().await;
                client
                    .submit_two_factor(code)
                    .await
                    .map_err(|error| failed(error.to_string()))?;
            }
            claim_if_session(state).await?;
            Ok(Value::Null)
        }
        "auth_two_factor_options" => {
            let mut client = state.client.lock().await;
            let options = client
                .two_factor_options()
                .await
                .map_err(|error| failed(error.to_string()))?;
            serde_json::to_value(options).map_err(|error| failed(error.to_string()))
        }
        "auth_request_code" => {
            let mut client = state.client.lock().await;
            client
                .request_code()
                .await
                .map_err(|error| failed(error.to_string()))?;
            Ok(Value::Null)
        }
        "auth_resend_code" => {
            let mut client = state.client.lock().await;
            client
                .resend_to_devices()
                .await
                .map_err(|error| failed(error.to_string()))?;
            Ok(Value::Null)
        }
        "auth_send_sms" => {
            let phone_id = u64_arg(args, "phoneId")?;
            let mut client = state.client.lock().await;
            client
                .send_sms(phone_id)
                .await
                .map_err(|error| failed(error.to_string()))?;
            Ok(Value::Null)
        }
        "auth_submit_sms_code" => {
            let phone_id = u64_arg(args, "phoneId")?;
            let code = string_arg(args, "code")?;
            {
                let mut client = state.client.lock().await;
                client
                    .submit_sms_code(phone_id, code)
                    .await
                    .map_err(|error| failed(error.to_string()))?;
            }
            claim_if_session(state).await?;
            Ok(Value::Null)
        }
        "account_services" => {
            let client = state.client.lock().await;
            Ok(json!(offered_services(&client.session().webservices)))
        }
        "account_unsent" => Ok(json!({
            "changes": 0,
            "files": 0,
            "photos": 0,
            "local": 0,
            "unknown": false,
        })),
        "auth_sign_out" => {
            let keep = args.get("keep").and_then(Value::as_bool).unwrap_or(false);
            {
                let mut client = state.client.lock().await;
                client
                    .sign_out()
                    .map_err(|error| failed(error.to_string()))?;
            }
            if !keep {
                let mut library = state.library.lock().await;
                library
                    .forget_account()
                    .map_err(|error| failed(error.to_string()))?;
            }
            Ok(Value::Null)
        }
        "account_info" => {
            let client = state.client.lock().await;
            let session = client.session();
            Ok(json!({
                "name": session.account_name.clone(),
                "email": session.account_email.clone().or_else(|| session.apple_id.clone()),
                "webAccessAllowed": session.gate.web_access_allowed(),
                "dataProtection": session.data_protection,
                "termsUpdateNeeded": session.gate.terms_update_needed(),
                "repairNeeded": session.gate.repair_needed(),
            }))
        }
        "data_access_status" => Ok(json!({
            "state": "open",
            "services": [],
            "problem": null,
        })),
        "outbox_status" => Ok(json!({ "waiting": [], "refused": [] })),
        "outbox_wake" => Ok(Value::Null),
        "sync_all" => {
            let refresh = sync_services(state, None).await;
            let value = serialized(&refresh)?;
            state.emit("quince://synced", value.clone());
            Ok(value)
        }
        "sync_some" => {
            let wanted: Vec<String> = args
                .get("services")
                .and_then(Value::as_array)
                .map(|services| {
                    services
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let refresh = sync_services(state, Some(&wanted)).await;
            let value = serialized(&refresh)?;
            state.emit("quince://synced", value.clone());
            Ok(value)
        }
        "sync_status" => serialized(sync_status_report(state).await),
        "note_folders" => library_read(state, |library| library.note_folders()).await,
        "note_counts" => library_read(state, |library| library.note_counts()).await,
        "notes_in" => {
            let folder = args
                .get("folderGuid")
                .and_then(Value::as_str)
                .map(str::to_owned);
            library_read(state, move |library| library.notes_in(folder.as_deref())).await
        }
        "notes_search" => {
            let query = string_arg(args, "query")?.to_owned();
            library_read(state, move |library| library.search_notes(&query)).await
        }
        "note_body" => {
            let guid = string_arg(args, "guid")?.to_owned();
            library_read(state, move |library| library.note_body(&guid)).await
        }
        "note_row" => {
            let guid = string_arg(args, "guid")?.to_owned();
            library_read(state, move |library| library.note(&guid)).await
        }
        "note_runs" => {
            let guid = string_arg(args, "guid")?.to_owned();
            let stored = {
                let library = state.library.lock().await;
                library
                    .note_runs(&guid)
                    .map_err(|error| failed(error.to_string()))?
            };
            Ok(stored
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_else(|| Value::Array(Vec::new())))
        }
        "note_pictures" => Ok(json!({})),
        "window_ready" | "window_theme" | "window_zoom" | "language_set" | "time_format_set" => {
            Ok(Value::Null)
        }
        "system_contrast" => Ok(json!(false)),
        _ => Err((
            StatusCode::NOT_IMPLEMENTED,
            format!("command {cmd} is not implemented yet"),
        )),
    }
}

fn offered_services(webservices: &Option<Value>) -> Vec<String> {
    let keys: Vec<&str> = webservices
        .as_ref()
        .and_then(Value::as_object)
        .map(|object| object.keys().map(String::as_str).collect())
        .unwrap_or_default();
    [
        ("reminders", "ckdatabasews"),
        ("notes", "ckdatabasews"),
        ("drivews", "drivews"),
        ("photos", "ckdatabasews"),
        ("calendar", "calendar"),
        ("contacts", "contacts"),
    ]
    .into_iter()
    .filter(|(_, service)| keys.contains(service))
    .map(|(app, _)| app.to_string())
    .collect()
}

async fn library_read<T, F>(state: &WorkerState, read: F) -> Result<Value, (StatusCode, String)>
where
    T: Serialize,
    F: FnOnce(&Library) -> quince_core::Result<T>,
{
    let library = state.library.lock().await;
    let value = read(&library).map_err(|error| failed(error.to_string()))?;
    serialized(value)
}

fn string_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, (StatusCode, String)> {
    args.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| failed(format!("missing string argument: {name}")))
}

fn u64_arg(args: &Value, name: &str) -> Result<u64, (StatusCode, String)> {
    args.get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| failed(format!("missing numeric argument: {name}")))
}
