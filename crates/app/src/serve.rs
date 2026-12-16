//! Process serving lifecycle: bind, accept, and graceful ctrl-c shutdown.

use tokio::sync::watch;

use crate::compose::AppServices;
use crate::{AppConfig, AppError, build};

/// Runs the proxy until ctrl-c requests graceful shutdown.
pub async fn run(config: AppConfig) -> Result<(), AppError> {
    let services = build(&config).await?;
    // Build copies required secrets into their owning boundaries; keeping the
    // static config alive would duplicate upstream and admin key material.
    drop(config);
    serve_services(services).await
}

pub(crate) async fn serve_services(services: AppServices) -> Result<(), AppError> {
    let (edge, console_router, console_bind) = services.into_parts();
    let edge_listener = tokio::net::TcpListener::bind(edge.config().bind())
        .await
        .map_err(|_| AppError::Serve("edge listener bind failed"))?;
    let console_listener = tokio::net::TcpListener::bind(&console_bind)
        .await
        .map_err(|_| AppError::Serve("console listener bind failed"))?;
    tracing::info!(
        edge_bind = edge.config().bind(),
        console_bind = console_bind.as_str(),
        "proxy serving"
    );

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    spawn_ctrlc_watcher(shutdown_tx);
    let edge_server = axum::serve(edge_listener, edge.router())
        .with_graceful_shutdown(shutdown_requested(shutdown_rx.clone()));
    let console_server = axum::serve(console_listener, console_router)
        .with_graceful_shutdown(shutdown_requested(shutdown_rx));
    tokio::try_join!(edge_server, console_server)
        .map_err(|_| AppError::Serve("http transport failed"))?;
    tracing::info!("proxy shutdown complete");
    Ok(())
}

/// Serves one router on one listener until ctrl-c requests shutdown.
///
/// Shared by the three split-composition binaries; the single-process
/// composition keeps its own two-listener serving above.
pub(crate) async fn serve_single(
    router: axum::Router,
    bind: String,
    label: &'static str,
) -> Result<(), AppError> {
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .map_err(|_| AppError::Serve("listener bind failed"))?;
    tracing::info!(bind = bind.as_str(), label, "service serving");
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    spawn_ctrlc_watcher(shutdown_tx);
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_requested(shutdown_rx))
        .await
        .map_err(|_| AppError::Serve("http transport failed"))?;
    tracing::info!(label, "service shutdown complete");
    Ok(())
}

fn spawn_ctrlc_watcher(shutdown: watch::Sender<bool>) {
    tokio::spawn(async move {
        match tokio::signal::ctrl_c().await {
            Ok(()) => {
                tracing::info!("ctrl-c received; graceful shutdown started");
                if shutdown.send(true).is_err() {
                    tracing::debug!("shutdown receivers already dropped");
                }
            }
            Err(error) => {
                tracing::warn!(%error, "ctrl-c watcher failed");
            }
        }
    });
}

async fn shutdown_requested(mut receiver: watch::Receiver<bool>) {
    if *receiver.borrow() {
        return;
    }
    while receiver.changed().await.is_ok() {
        if *receiver.borrow() {
            return;
        }
    }
}
