//! Notes sync and the report the worker returns to every window.

use std::time::Instant;

use axum::http::StatusCode;
use quince_core::Library;
use quince_sync::pass::{label as service_label, Outcome, Report};
use quince_sync::queue::ACCOUNT_KEY;
use serde::Serialize;
use serde_json::Value;

use crate::http::failed;
use crate::worker::WorkerState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Refresh {
    services: Vec<Report>,
    as_of: Option<i64>,
    took_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed: Option<Vec<String>>,
}

pub(crate) fn serialized<T: Serialize>(value: T) -> Result<Value, (StatusCode, String)> {
    serde_json::to_value(value).map_err(|error| failed(error.to_string()))
}

fn static_service(name: &str) -> Option<&'static str> {
    match name {
        "notes" => Some("notes"),
        "reminders" => Some("reminders"),
        "calendar" => Some("calendar"),
        "contacts" => Some("contacts"),
        "drive" | "drivews" => Some("drive"),
        "photos" => Some("photos"),
        _ => None,
    }
}

fn service_report(
    service: &'static str,
    outcome: Outcome,
    detail: Option<String>,
    last_synced_at: Option<i64>,
) -> Report {
    Report {
        service,
        label: service_label(service),
        outcome,
        detail,
        kind: None,
        params: Default::default(),
        last_synced_at,
        changed: false,
        items: None,
        more: false,
        passing: false,
    }
}

pub(crate) fn claim_library(library: &mut Library, dsid: &str) -> Result<(), String> {
    let tag = quince_sync::queue::account_tag(dsid);
    let known = library.state(ACCOUNT_KEY).map_err(|e| e.to_string())?;
    if known.as_deref() == Some(tag.as_str()) {
        return Ok(());
    }
    if known.is_some() || library.holds_account().map_err(|e| e.to_string())? {
        library.forget_account().map_err(|e| e.to_string())?;
    }
    library
        .set_state(ACCOUNT_KEY, &tag)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) async fn claim_if_session(state: &WorkerState) -> Result<(), (StatusCode, String)> {
    let dsid = state.client.lock().await.session().dsid.clone();
    if let Some(dsid) = dsid {
        let mut library = state.library.lock().await;
        claim_library(&mut library, &dsid).map_err(failed)?;
    }
    Ok(())
}

async fn last_synced(state: &WorkerState, service: &str) -> Option<i64> {
    let library = state.library.lock().await;
    library
        .sync_health()
        .ok()?
        .into_iter()
        .find(|health| health.service == service)?
        .last_synced_at
}

async fn sync_notes_once(state: &WorkerState) -> Result<Option<i64>, (Outcome, String)> {
    let (http, root, params, dsid) = {
        let client = state.client.lock().await;
        if client.session().webservices.is_none() {
            return Err((Outcome::Failed, "Sign in to iCloud first.".into()));
        }
        let root = client
            .session()
            .service_url("ckdatabasews")
            .ok_or_else(|| {
                (
                    Outcome::Unavailable,
                    "Apple hasn't offered CloudKit for this account.".to_string(),
                )
            })?
            .to_string();
        (
            client.http().clone(),
            root,
            client.service_params(),
            client.session().dsid.clone(),
        )
    };

    if let Some(dsid) = dsid {
        let mut library = state.library.lock().await;
        claim_library(&mut library, &dsid).map_err(|error| (Outcome::Failed, error))?;
    }

    let (since, shared) = {
        let library = state.library.lock().await;
        let since = library
            .sync_token("notes")
            .map_err(|error| (Outcome::Failed, error.to_string()))?;
        let shared = quince_icloud::notes::shared_zones(&library)
            .map_err(|error| (Outcome::Failed, error.to_string()))?;
        (since, shared)
    };

    let fetched =
        quince_icloud::notes::fetch_cloudkit(&http, &root, params, since.as_deref(), &shared)
            .await
            .map_err(|error| (Outcome::Failed, error.to_string()))?;
    {
        let mut library = state.library.lock().await;
        quince_icloud::notes::apply_cloudkit(&mut library, fetched)
            .map_err(|error| (Outcome::Failed, error.to_string()))?;
    }
    Ok(last_synced(state, "notes").await)
}

async fn refresh_notes(state: &WorkerState) -> Report {
    match sync_notes_once(state).await {
        Ok(last) => service_report("notes", Outcome::Ok, None, last),
        Err((outcome, detail)) => service_report(
            "notes",
            outcome,
            Some(detail),
            last_synced(state, "notes").await,
        ),
    }
}

pub(crate) async fn sync_services(state: &WorkerState, wanted: Option<&[String]>) -> Refresh {
    let started = Instant::now();
    let mut reports = Vec::new();
    match wanted {
        None => reports.push(refresh_notes(state).await),
        Some(services) => {
            let mut synced_notes = false;
            for name in services {
                if name == "notes" {
                    if !synced_notes {
                        reports.push(refresh_notes(state).await);
                        synced_notes = true;
                    }
                    continue;
                }
                if let Some(service) = static_service(name) {
                    reports.push(service_report(
                        service,
                        Outcome::Unavailable,
                        Some("This service is not wired into the fnOS build yet.".into()),
                        last_synced(state, service).await,
                    ));
                }
            }
        }
    }
    let as_of = {
        let library = state.library.lock().await;
        library.oldest_sync(&["notes"]).ok().flatten()
    };
    Refresh {
        services: reports,
        as_of,
        took_ms: started.elapsed().as_millis() as u64,
        changed: None,
    }
}

pub(crate) async fn sync_status_report(state: &WorkerState) -> Refresh {
    let (health, as_of) = {
        let library = state.library.lock().await;
        (
            library.sync_health().unwrap_or_default(),
            library.oldest_sync(&["notes"]).ok().flatten(),
        )
    };
    let notes = health.iter().find(|health| health.service == "notes");
    let error = notes.and_then(|health| health.last_error.clone());
    let report = service_report(
        "notes",
        if error.is_some() {
            Outcome::Failed
        } else {
            Outcome::Ok
        },
        error,
        notes.and_then(|health| health.last_synced_at),
    );
    Refresh {
        services: vec![report],
        as_of,
        took_ms: 0,
        changed: None,
    }
}
