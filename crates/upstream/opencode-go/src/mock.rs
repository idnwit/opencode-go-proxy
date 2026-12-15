//! In-process fake upstream speaking canned HTTP over a loopback TCP socket.
//! Deterministic, no real network, per .rules/verification.md rule 6.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

/// One scripted server action for a connection.
pub(crate) enum Step {
    /// Write bytes to the client.
    Write(Vec<u8>),
    /// Wait until the test fires this notify.
    Wait(Arc<Notify>),
    /// Stall forever, keeping the connection open.
    Hang,
}

/// A scripted fake upstream. Each accepted connection pops one script.
pub(crate) struct MockServer {
    addr: std::net::SocketAddr,
    scripts: Arc<Mutex<VecDeque<Vec<Step>>>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl MockServer {
    /// Spawns a server expecting exactly `scripts.len()` connections.
    pub(crate) async fn spawn(scripts: Vec<Vec<Step>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("loopback bind always works");
        let addr = listener.local_addr().expect("bound socket has an address");
        let server = Self {
            addr,
            scripts: Arc::new(Mutex::new(VecDeque::from(scripts))),
            requests: Arc::new(Mutex::new(Vec::new())),
        };
        let scripts = Arc::clone(&server.scripts);
        let requests = Arc::clone(&server.requests);
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let script = {
                    let mut guard = scripts.lock().expect("scripts lock");
                    guard.pop_front()
                };
                let requests = Arc::clone(&requests);
                tokio::spawn(async move {
                    handle_connection(stream, script, requests).await;
                });
            }
        });
        server
    }

    /// The `http://` base URL of this fake upstream.
    pub(crate) fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Captured raw request heads, one per connection.
    pub(crate) fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests lock").clone()
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    script: Option<Vec<Step>>,
    requests: Arc<Mutex<Vec<String>>>,
) {
    let Some(script) = script else { return };
    if let Some(head) = read_request_head(&mut stream).await {
        requests.lock().expect("requests lock").push(head);
    }
    for step in script {
        match step {
            Step::Write(bytes) => {
                if stream.write_all(&bytes).await.is_err() {
                    return;
                }
            }
            Step::Wait(notify) => notify.notified().await,
            Step::Hang => std::future::pending::<()>().await,
        }
    }
}

/// Reads the request head plus any content-length body; returns the raw head.
async fn read_request_head(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::new();
    let head_end = loop {
        let mut byte = [0u8; 1];
        if stream.read_exact(&mut byte).await.is_err() {
            return None;
        }
        buf.push(byte[0]);
        if buf.len() >= 4 && buf[buf.len() - 4..] == *b"\r\n\r\n" {
            break buf.len();
        }
        if buf.len() > 64 * 1024 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let content_length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let mut body = vec![0u8; content_length];
    if content_length > 0 && stream.read_exact(&mut body).await.is_err() {
        return None;
    }
    Some(head)
}

/// Builds a fixed-length canned response script.
pub(crate) fn simple_response(status: u16, content_type: &str, body: &str) -> Vec<Step> {
    let head = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    vec![Step::Write(head.into_bytes())]
}

/// Builds a chunked-streaming response head step.
pub(crate) fn chunked_head(status: u16) -> Step {
    Step::Write(
        format!("HTTP/1.1 {status} X\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nx-upstream: test\r\n\r\n")
            .into_bytes(),
    )
}

/// Frames payload bytes as one HTTP chunk write step.
pub(crate) fn chunk(payload: &str) -> Step {
    Step::Write(format!("{:x}\r\n{payload}\r\n", payload.len()).into_bytes())
}

/// The terminating chunk write step.
pub(crate) fn chunk_end() -> Step {
    Step::Write(b"0\r\n\r\n".to_vec())
}

/// Small delay helper for tests that must not hang.
pub(crate) const TEST_TIMEOUT: Duration = Duration::from_secs(5);
