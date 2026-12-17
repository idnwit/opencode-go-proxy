//! Boundary contract tests that must not depend on forwarding: response-side
//! hop-by-hop stripping driven through a hand-rolled handler. Exchange stream
//! error ordering is covered by the routes unit tests.

use std::sync::Arc;

use ocp_edge_http::inference_router;

fn chat_body() -> &'static [u8] {
    br#"{"model":"gpt-test","stream":true}"#
}

/// Spawns the inference router on a loopback ephemeral port.
async fn spawn_server(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve");
    });
    format!("http://{addr}")
}

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

/// A stateless handler whose response head carries hop-by-hop headers, for
/// boundary tests that must not depend on forwarding.
struct StubHandler;

struct StubExchange {
    head: ocp_edge_api::InferenceResponseHead,
    chunks: std::collections::VecDeque<Vec<u8>>,
}

impl ocp_edge_api::InferenceExchange for StubExchange {
    fn head(&self) -> &ocp_edge_api::InferenceResponseHead {
        &self.head
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ocp_edge_api::ProxyError> {
        Ok(self.chunks.pop_front())
    }

    async fn cancel(self) -> Result<(), ocp_edge_api::ProxyError> {
        Ok(())
    }
}

impl ocp_edge_api::InferenceHandler for StubHandler {
    type Exchange = StubExchange;

    async fn open(
        &self,
        _request: ocp_edge_api::InferenceRequest,
    ) -> Result<Self::Exchange, ocp_edge_api::ProxyError> {
        let head = ocp_edge_api::InferenceResponseHead::new(
            200,
            vec![
                ocp_edge_api::DownstreamHeader::new(
                    "content-type".to_owned(),
                    "text/event-stream".to_owned(),
                ),
                ocp_edge_api::DownstreamHeader::new(
                    "connection".to_owned(),
                    "x-evil-hop".to_owned(),
                ),
                ocp_edge_api::DownstreamHeader::new(
                    "x-evil-hop".to_owned(),
                    "must-not-forward".to_owned(),
                ),
                ocp_edge_api::DownstreamHeader::new(
                    "x-end-to-end".to_owned(),
                    "visible".to_owned(),
                ),
            ],
        );
        Ok(StubExchange {
            head,
            chunks: vec![b"data: one\n\n".to_vec()].into(),
        })
    }
}

#[tokio::test]
async fn response_side_strips_connection_nominated_headers() {
    let handler = Arc::new(StubHandler);
    let url = spawn_server(inference_router(handler)).await;
    let response = client()
        .post(format!("{url}/openai/v1/chat/completions"))
        .header("authorization", "Bearer anything")
        .body(chat_body())
        .send()
        .await
        .expect("response");
    for stripped in ["connection", "x-evil-hop"] {
        assert!(
            response.headers().get(stripped).is_none(),
            "case={stripped} must be stripped from the downstream response"
        );
    }
    assert_eq!(
        response.headers().get("x-end-to-end").expect("kept"),
        "visible",
        "end-to-end headers pass through"
    );
}
