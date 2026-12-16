//! Deadline integration tests: one endpoint deadline covers connect, headers,
//! and the response body. A peer that stalls mid-body must not pin the
//! validate hot path or a console page render open indefinitely.

use std::time::Duration;

use ocp_internal_api::{PoolSyncRequest, ServiceToken};
use ocp_internal_client::{ClientError, ConsoleClient, InternalClient};
use ocp_kernel_accounts::UserId;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// Starts a raw loopback HTTP server that answers headers and a partial JSON
/// body, then keeps the connection open forever. The receiver fires once the
/// partial body is on the wire so paused-time tests can advance deterministically.
async fn spawn_stalled_body_server() -> (String, tokio::sync::oneshot::Receiver<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut buf = vec![0u8; 4096];
        let mut seen = Vec::new();
        while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = socket.read(&mut buf).await.expect("read request");
            if read == 0 {
                return;
            }
            seen.extend_from_slice(&buf[..read]);
            if seen.len() > 16_384 {
                return;
            }
        }
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 128\r\n\r\n{\"keys\":[]",
            )
            .await
            .expect("write partial response");
        let _ = tx.send(());
        std::future::pending::<()>().await;
    });
    (format!("http://{addr}"), rx)
}

fn client(base: &str) -> InternalClient {
    InternalClient::new(base, ServiceToken::new(TOKEN).expect("token")).expect("client")
}

#[tokio::test(start_paused = true)]
async fn internal_endpoint_deadline_covers_response_body() {
    let (base, body_started) = spawn_stalled_body_server().await;
    let client = client(&base);
    let call = tokio::spawn(async move { client.pool_sync(&PoolSyncRequest::default()).await });
    body_started.await.expect("response body started");

    tokio::time::advance(Duration::from_secs(11)).await;
    let result = call.await.expect("client task");
    assert_eq!(
        result.err(),
        Some(ClientError::Unreachable),
        "case=mid-body-stall-is-unreachable"
    );
}

#[tokio::test(start_paused = true)]
async fn console_endpoint_deadline_covers_response_body() {
    let (base, body_started) = spawn_stalled_body_server().await;
    let client = ConsoleClient::new(client(&base));
    let member = UserId::new("user-1");
    let call = tokio::spawn(async move {
        client
            .provision(&member, "user-1", "user@example.com", "User", None)
            .await
    });
    body_started.await.expect("response body started");

    tokio::time::advance(Duration::from_secs(11)).await;
    let result = call.await.expect("client task");
    assert!(
        matches!(result, Err(ocp_console_usecases::ConsoleError::Backend)),
        "case=console-mid-body-stall-is-backend"
    );
}
