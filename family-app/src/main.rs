use std::{error::Error, future::Future, path::Path, process::ExitCode};

use family_app::cors::{ALLOWED_ORIGINS_VAR, AllowedOrigins};
use tokio::net::TcpListener;

const DEFAULT_ADDR: &str = "127.0.0.1:8080";

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("family-app: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Starts the server and runs it until Ctrl-C or SIGTERM. The error is the
/// startup failure or server error to report, without the `family-app: `
/// prefix.
async fn run() -> Result<(), Box<dyn Error>> {
    // Listen for the stop signals before announcing the address, so a signal
    // sent as soon as the address is printed still stops the server cleanly.
    let shutdown = shutdown()?;
    let data_dir = std::env::var_os("FAMILY_APP_DATA_DIR")
        .filter(|dir| !dir.is_empty())
        .ok_or("FAMILY_APP_DATA_DIR is not set or empty; set it to the data volume's directory")?;
    // Kept for the life of the process, by the router's handlers.
    let db = family_app::db::open(Path::new(&data_dir)).await?;
    eprintln!(
        "family-app: database {}",
        Path::new(&data_dir).join(family_app::db::DB_FILE).display()
    );
    let allowed_origins = AllowedOrigins::from_lookup(|name| std::env::var_os(name));
    if allowed_origins.is_empty() {
        eprintln!("family-app: no CORS; set {ALLOWED_ORIGINS_VAR} to allow a browser app");
    }
    let addr = std::env::var("FAMILY_APP_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_owned());
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|err| format!("cannot listen on {addr}: {err}"))?;
    eprintln!("family-app: listening on {addr}");
    axum::serve(listener, family_app::app_with_cors(db, allowed_origins))
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

/// Resolves on Ctrl-C (SIGINT) or SIGTERM, so a stop signal ends the server
/// cleanly. The handlers are registered when this is called, and if one
/// cannot be, startup fails rather than leaving a server that can't stop.
#[cfg(unix)]
fn shutdown() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {},
            _ = terminate.recv() => {},
        }
    })
}

/// Resolves on Ctrl-C.
#[cfg(not(unix))]
fn shutdown() -> std::io::Result<impl Future<Output = ()>> {
    Ok(async {
        let _ = tokio::signal::ctrl_c().await;
    })
}
