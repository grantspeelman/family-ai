use registry::{
    accounts::{AccountStore, db_path_from},
    cors::AllowedOrigins,
    fly::{FlyClient, FlyConfig},
    provisioning::{Provisioner, machine_port_from},
};
use std::{error::Error, future::Future, net::SocketAddr, process::ExitCode};

use tokio::net::TcpListener;

const DEFAULT_ADDR: &str = "127.0.0.1:8080";
const FLY_HOSTNAME_VAR: &str = "FLY_API_HOSTNAME";

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("registry: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Starts the server and runs it until Ctrl-C or SIGTERM. The error is the
/// startup failure or server error to report, without the `registry: ` prefix.
async fn run() -> Result<(), Box<dyn Error>> {
    // Listen for the stop signals before announcing the address, so a signal
    // sent as soon as the address is printed still stops the server cleanly.
    let shutdown = shutdown()?;
    let provisioner = provisioner_from_env()?;
    if provisioner.is_none() {
        eprintln!(
            "registry: {FLY_HOSTNAME_VAR} is not set, so provisioning is disabled \
             and createAccount returns PROVISIONING_UNAVAILABLE"
        );
    }
    let db_path = db_path_from(|name| std::env::var_os(name))?;
    let store = AccountStore::open(&db_path)
        .await
        .map_err(|err| format!("cannot open {}: {err}", db_path.display()))?;
    let count = store
        .fail_interrupted()
        .await
        .map_err(|err| format!("cannot mark interrupted provisioning as failed: {err}"))?;
    if count > 0 {
        eprintln!("registry: marked {count} interrupted provisioning(s) as failed");
    }
    let addr = std::env::var("REGISTRY_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_owned());
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|err| format!("cannot listen on {addr}: {err}"))?;
    // The bound address, so a port of 0 shows the port the OS picked.
    let bound = listener
        .local_addr()
        .map_or(addr, |bound| bound.to_string());
    eprintln!("registry: listening on {bound}");
    let allowed_origins = AllowedOrigins::from_lookup(|name| std::env::var_os(name));
    let app = registry::app_with_cors(store, provisioner, allowed_origins);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?;
    Ok(())
}

/// Reads the Fly and machine port config. `Ok(None)` when `FLY_API_HOSTNAME`
/// is unset or empty. Errors name the variable and never contain the token.
fn provisioner_from_env() -> Result<Option<Provisioner>, Box<dyn Error>> {
    let machine_port = machine_port_from(|name| std::env::var_os(name))?;
    if std::env::var_os(FLY_HOSTNAME_VAR).is_none_or(|value| value.is_empty()) {
        return Ok(None);
    }
    let client = FlyClient::new(FlyConfig::from_env()?)?;
    Ok(Some(Provisioner::new(client, machine_port)))
}

/// Resolves on Ctrl-C (SIGINT) or SIGTERM, so `docker stop` ends the server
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
