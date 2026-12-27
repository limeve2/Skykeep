//! Environment, directory and shutdown helpers shared by both processes.

use std::env;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};

pub(crate) fn arg_value<'a>(args: &'a [String], flag: &str) -> Result<&'a str> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .map(String::as_str)
        .ok_or_else(|| anyhow!("missing {flag}"))
}

pub(crate) fn state_dir() -> Result<PathBuf> {
    env::var_os("SKYKEEP_STATE_DIR")
        .or_else(|| env::var_os("TRIM_PKGVAR"))
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("TRIM_PKGVAR (or SKYKEEP_STATE_DIR) is not set"))
}

pub(crate) fn private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).with_context(|| format!("cannot make {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("cannot chmod {}", path.display()))?;
    }
    Ok(())
}

pub(crate) async fn shutdown_signal() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = interrupt => {}
        _ = terminate => {}
    }
}
