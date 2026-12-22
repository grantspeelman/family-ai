use std::{error::Error, future::Future, process::ExitCode};

use tokio::net::TcpListener;

/// Fly's own Machines API port on its private network, and not the registry's 8080.
const DEFAULT_ADDR: &str = "127.0.0.1:4280";

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("fly-mock: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Starts the server and runs it until Ctrl-C or SIGTERM. The error is the
/// startup failure or server error to report, without the `fly-mock: ` prefix.
async fn run() -> Result<(), Box<dyn Error>> {
    // Listen for the stop signals before announcing the address, so a signal
    // sent as soon as the address is printed still stops the server cleanly.
    let shutdown = shutdown()?;
    let settings = fly_mock::Settings::from_env()?;
    let addr = std::env::var("FLY_MOCK_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_string());
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|err| format!("cannot listen on {addr}: {err}"))?;
    // The bound address, so a port of 0 shows the port the OS picked.
    let bound = listener
        .local_addr()
        .map_or(addr, |bound| bound.to_string());
    eprintln!("fly-mock: listening on {bound}");
    // Returning, not `process::exit`, is what stops the family apps: it drops
    // the router, along with any clone a connection task still holds when the
    // runtime shuts down, and dropping the router kills the child processes.
    axum::serve(listener, fly_mock::app_with(settings))
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

/// Resolves on Ctrl-C (SIGINT) or SIGTERM. The handlers are registered when
/// this is called, and if one cannot be, startup fails rather than leaving a
/// server that can't stop.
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
