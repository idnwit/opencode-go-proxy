//! Process serving lifecycle: bind, accept, and bounded graceful shutdown on
//! ctrl-c or SIGTERM.

use std::future::{IntoFuture, pending};
use std::time::Duration;

use tokio::sync::watch;

use crate::AppError;

/// How long open connections may finish after a shutdown request.
///
/// Container runtimes kill ten seconds after SIGTERM by default. Draining
/// ends well before that, so the proxy's final usage flush
/// ([`crate::usage_rollup::FINAL_FLUSH_TIMEOUT`]) still fits.
pub(crate) const GRACEFUL_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Serves one router on one listener until ctrl-c or SIGTERM requests
/// shutdown, then drains for at most [`GRACEFUL_DRAIN_TIMEOUT`].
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
    spawn_signal_watcher(shutdown_tx);
    serve_until(listener, router, shutdown_rx, GRACEFUL_DRAIN_TIMEOUT).await?;
    tracing::info!(label, "service shutdown complete");
    Ok(())
}

/// Serves until shutdown is requested and connections drain, or the drain
/// deadline passes with some still open.
async fn serve_until(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    shutdown: watch::Receiver<bool>,
    drain: Duration,
) -> Result<(), AppError> {
    let server = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_requested(shutdown.clone()))
        .into_future();
    tokio::select! {
        served = server => served.map_err(|_| AppError::Serve("http transport failed")),
        () = drain_expired(shutdown, drain) => {
            tracing::warn!("drain deadline passed; abandoning open connections");
            Ok(())
        }
    }
}

async fn drain_expired(shutdown: watch::Receiver<bool>, drain: Duration) {
    shutdown_requested(shutdown).await;
    tokio::time::sleep(drain).await;
}

fn spawn_signal_watcher(shutdown: watch::Sender<bool>) {
    tokio::spawn(async move {
        let signal = tokio::select! {
            () = interrupted() => "ctrl-c",
            () = terminated() => "SIGTERM",
        };
        tracing::info!(signal, "graceful shutdown started");
        if shutdown.send(true).is_err() {
            tracing::debug!("shutdown receivers already dropped");
        }
    });
}

/// Resolves on ctrl-c; a failed watcher never requests shutdown.
async fn interrupted() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::warn!(%error, "ctrl-c watcher failed");
        pending::<()>().await;
    }
}

/// Resolves on SIGTERM, the stop signal of container runtimes and service
/// managers; a failed watcher never requests shutdown.
#[cfg(unix)]
async fn terminated() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut terminate) => {
            terminate.recv().await;
        }
        Err(error) => {
            tracing::warn!(%error, "SIGTERM watcher failed");
            pending::<()>().await;
        }
    }
}

#[cfg(not(unix))]
async fn terminated() {
    pending::<()>().await;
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

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    #[tokio::test]
    async fn stalled_connection_cannot_outlast_the_drain_deadline() {
        let entered = std::sync::Arc::new(tokio::sync::Notify::new());
        let signal = std::sync::Arc::clone(&entered);
        let router = axum::Router::new().route(
            "/",
            axum::routing::get(move || async move {
                signal.notify_one();
                pending::<()>().await;
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (shutdown, requested) = watch::channel(false);
        let drain = Duration::from_millis(100);
        let server = tokio::spawn(serve_until(listener, router, requested, drain));

        let mut client = tokio::net::TcpStream::connect(addr).await.expect("connect");
        client
            .write_all(b"GET / HTTP/1.1\r\nhost: test\r\n\r\n")
            .await
            .expect("request");
        entered.notified().await;
        shutdown.send(true).expect("server listening");
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("case=drain-bounded")
            .expect("no panic")
            .expect("clean exit");
        drop(client);
    }

    #[tokio::test]
    async fn request_in_flight_finishes_within_the_drain() {
        let entered = std::sync::Arc::new(tokio::sync::Notify::new());
        let signal = std::sync::Arc::clone(&entered);
        let router = axum::Router::new().route(
            "/",
            axum::routing::get(move || async move {
                signal.notify_one();
                tokio::time::sleep(Duration::from_millis(100)).await;
                "finished"
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (shutdown, requested) = watch::channel(false);
        let drain = Duration::from_secs(5);
        let server = tokio::spawn(serve_until(listener, router, requested, drain));

        let mut client = tokio::net::TcpStream::connect(addr).await.expect("connect");
        client
            .write_all(b"GET / HTTP/1.1\r\nhost: test\r\n\r\n")
            .await
            .expect("request");
        entered.notified().await;
        shutdown.send(true).expect("server listening");
        let mut response = String::new();
        client
            .read_to_string(&mut response)
            .await
            .expect("response");
        assert!(
            response.ends_with("finished"),
            "case=drained got={response}"
        );
        server.await.expect("no panic").expect("clean exit");
    }
}
