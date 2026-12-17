//! Process serving lifecycle: bind, accept, and graceful ctrl-c shutdown.

use tokio::sync::watch;

use crate::AppError;

/// Serves one router on one listener until ctrl-c requests shutdown.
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
