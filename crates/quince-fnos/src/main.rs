//! Skykeep on fnOS, headless.
//!
//! fnOS gives one package one gateway socket (`app.sock`) and one lifecycle. Skykeep
//! keeps one Apple account per library, so the supervisor owns that socket and starts
//! a worker process per NAS user. Each worker keeps its own library and session under
//! `TRIM_PKGVAR/users/<uid>/`.
//!
//! The code is split by process and concern: [`supervisor`] owns the gateway socket,
//! workers and the event relay; [`worker`] owns one user's session, library and event
//! bus; [`commands`] is the worker's command surface; [`sync`] contains service passes
//! and reports; [`http`] and [`util`] hold shared response and process helpers.

mod commands;
mod http;
mod supervisor;
mod sync;
mod util;
mod worker;

use std::env;

use anyhow::Result;

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("skykeep-fnos: {error:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|arg| arg == "--worker") {
        return worker::run_worker(&args).await;
    }
    supervisor::run_supervisor().await
}
