//! Boundary contract tests that must not depend on forwarding: the erased
//! exchange error surface and response-side hop-by-hop stripping, driven
//! through a hand-rolled handler.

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

/// A handler whose exchange head carries hop-by-hop headers and whose stream
/// optionally fails mid-body, for boundary tests that must not depend on
/// forwarding.
struct BrokenHandler {
    fail_mid_stream: bool,
}

struct BrokenExchange {
    head: ocp_edge_api::InferenceResponseHead,
    chunks: std::collections::VecDeque<Vec<u8>>,
    yielded_error: bool,
}

impl ocp_edge_api::InferenceExchange for BrokenExchange {
    fn head(&self) -> &ocp_edge_api::InferenceResponseHead {
        &self.head
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ocp_edge_api::ProxyError> {
        if let Some(chunk) = self.chunks.pop_front() {
            return Ok(Some(chunk));
        }
        if self.yielded_error {
            return Ok(None);
        }
        self.yielded_error = true;
        Err(ocp_edge_api::ProxyError::new(
            ocp_edge_api::ErrorCode::UpstreamUnreachableError,
            "stream broke mid-body",
        ))
    }

    async fn cancel(self) -> Result<(), ocp_edge_api::ProxyError> {
        Ok(())
    }
}

impl ocp_edge_api::InferenceHandler for BrokenHandler {
    type Exchange = BrokenExchange;

    async fn open(
        &self,
        _request: ocp_edge_api::InferenceRequest,
    ) -> Result<Self::Exchange, ocp_edge_api::ProxyError> {
        if !self.fail_mid_stream {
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
            return Ok(BrokenExchange {
                head,
                chunks: vec![b"data: one\n\n".to_vec()].into(),
                yielded_error: true,
            });
        }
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
        Ok(BrokenExchange {
            head,
            chunks: vec![b"data: one\n\n".to_vec()].into(),
            yielded_error: false,
        })
    }
}

#[tokio::test]
async fn erased_exchange_errors_surface_as_stream_failure_not_eof() {
    let handler = Arc::new(BrokenHandler {
        fail_mid_stream: true,
    });
    let open = ocp_edge_http::erase_inference!(handler);
    let request = ocp_edge_api::InferenceRequest::new(
        ocp_pipeline_core::ProtocolFamily::OpenAiChatCompletions,
        "/openai/v1/chat/completions".to_owned(),
        vec![],
        chat_body().to_vec(),
        ocp_edge_api::DownstreamCredential::new("x".to_owned()),
        None,
    )
    .expect("request");
    let exchange = open(request).await.expect("opens");
    use futures_util::StreamExt;
    let items: Vec<_> = exchange.into_stream().collect().await;
    assert_eq!(items.len(), 2, "one chunk then one terminal error");
    assert_eq!(items[0].as_ref().expect("chunk"), b"data: one\n\n");
    assert!(
        items[1].is_err(),
        "exchange error surfaces as a stream error item, never silent EOF"
    );
}

#[tokio::test]
async fn response_side_strips_connection_nominated_headers() {
    let handler = Arc::new(BrokenHandler {
        fail_mid_stream: false,
    });
    let open = ocp_edge_http::erase_inference!(handler);
    let url = spawn_server(inference_router(open)).await;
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
