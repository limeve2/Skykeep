//! Shared HTTP responses and the liveness probe.

use axum::body::Body;
use axum::http::{Response, StatusCode};
use axum::Json;
use serde_json::{json, Value};

pub(crate) async fn health() -> Json<serde_json::Value> {
    Json(json!({
        "service": "skykeep-fnos",
        "version": env!("CARGO_PKG_VERSION"),
        "ok": true,
    }))
}

pub(crate) fn failed(message: impl Into<String>) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, message.into())
}

pub(crate) fn json_response(status: StatusCode, value: Value) -> Response<Body> {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(value.to_string()))
        .expect("json response")
}

pub(crate) fn json_error(status: StatusCode, message: &str) -> Response<Body> {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(json!({ "error": message }).to_string()))
        .expect("json error response")
}
