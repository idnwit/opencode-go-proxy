//! Mock opencode-go provider server for end-to-end tests and containerized
//! dev deployments. One implementation serves both in-process test harnesses
//! (`spawn` on an ephemeral loopback port) and standalone binaries.
//!
//! Protocol shapes are real: event sequences, usage objects, and the
//! `opencode` cost extension mirror the fixtures in
//! `crates/pipeline/transforms/src/metering_tests.rs`, which encode
//! `docs/specs/providers/01-opencode-go.md`. Error injection keys on the exact
//! bearer credential so tests control failover scenarios per upstream key.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};

/// Per-key injected behavior, looked up by exact bearer credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Behavior {
    /// Serve protocol-correct success responses.
    Valid,
    /// Every inference request fails 429 before any byte.
    Always429,
    /// Every inference request fails 500 before any byte.
    Always500,
}

/// One captured upstream request: what the proxy actually sent.
#[derive(Clone, Debug)]
pub struct Capture {
    /// HTTP method.
    pub method: String,
    /// Request path.
    pub path: String,
    /// The exact `authorization` header value, when present.
    pub authorization: Option<String>,
    /// Raw request body bytes.
    pub body: Vec<u8>,
}

struct MockState {
    behaviors: HashMap<String, Behavior>,
    captures: Mutex<Vec<Capture>>,
}

/// A running fake opencode-go server bound on loopback.
pub struct MockUpstream {
    url: String,
    state: Arc<MockState>,
}

/// Fixed token and cost numbers so tests assert exact metering output.
pub const INPUT_TOKENS: u64 = 12;
/// Fixed output tokens.
pub const OUTPUT_TOKENS: u64 = 5;
/// Fixed cost in dollars; 0.0015 USD is exactly 1500 micro-USD.
pub(crate) const COST_LEXEME: &str = "0.0015";
/// Fixed cost in integer micro-USD after normalization.
pub const COST_MICRO_USD: u64 = 1500;

const TOTAL_TOKENS: u64 = INPUT_TOKENS + OUTPUT_TOKENS;

impl MockUpstream {
    /// Spawns the mock on a bind address with a per-key behavior table; keys
    /// absent from the table behave as [`Behavior::Valid`]. Tests pass
    /// `"127.0.0.1:0"` for an ephemeral loopback port; containerized dev
    /// deployments pass a fixed bind through the crate's binary target.
    pub async fn spawn_on(bind: &str, behaviors: Vec<(String, Behavior)>) -> Self {
        let state = Arc::new(MockState {
            behaviors: behaviors.into_iter().collect(),
            captures: Mutex::new(Vec::new()),
        });
        let app = Self::router(state.clone());
        let listener = tokio::net::TcpListener::bind(bind)
            .await
            .expect("mock bind");
        let addr = listener.local_addr().expect("local addr");
        tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("mock upstream serves");
        });
        Self {
            url: format!("http://{addr}"),
            state,
        }
    }

    /// The `http://` base URL used as `OCP_UPSTREAM_BASE_URL`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Every captured request in arrival order.
    pub fn captures(&self) -> Vec<Capture> {
        self.state.captures.lock().expect("captures lock").clone()
    }

    fn router(state: Arc<MockState>) -> Router {
        Router::new()
            .route("/anthropic/v1/messages", post(anthropic_messages))
            .route("/openai/v1/responses", post(openai_responses))
            .route("/openai/v1/chat/completions", post(chat_completions))
            .route("/v1/models", get(models))
            .route("/v1/usage", get(usage))
            .with_state(state)
    }
}

fn bearer_key(headers: &HeaderMap) -> Option<String> {
    let value = headers.get("authorization")?.to_str().ok()?;
    value.strip_prefix("Bearer ").map(str::to_owned)
}

fn capture(state: &MockState, method: &str, path: &str, headers: &HeaderMap, body: &[u8]) {
    state.captures.lock().expect("captures lock").push(Capture {
        method: method.to_owned(),
        path: path.to_owned(),
        authorization: headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned),
        body: body.to_vec(),
    });
}

/// Behavior decisions key on the exact bearer credential so a test picks
/// failover scenarios purely through key material.
fn injected(state: &MockState, headers: &HeaderMap) -> Option<Response> {
    let key = bearer_key(headers)?;
    let behavior = state
        .behaviors
        .get(&key)
        .copied()
        .unwrap_or(Behavior::Valid);
    let (status, kind) = match behavior {
        Behavior::Valid => return None,
        Behavior::Always429 => (StatusCode::TOO_MANY_REQUESTS, "rate_limit_error"),
        Behavior::Always500 => (StatusCode::INTERNAL_SERVER_ERROR, "api_error"),
    };
    let body = format!(
        r#"{{"type":"error","error":{{"type":"{kind}","message":"injected upstream failure"}}}}"#
    );
    Some((status, [("content-type", "application/json")], body).into_response())
}

fn request_model(body: &[u8]) -> String {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("model").and_then(|m| m.as_str()).map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

fn wants_stream(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("stream").and_then(|s| s.as_bool()))
        .unwrap_or(false)
}

fn opencode_extension() -> String {
    format!(
        r#""opencode":{{"cost":{COST_LEXEME},"billing_source":"go","allowance":100,"tokens":{{"input":{INPUT_TOKENS},"output":{OUTPUT_TOKENS},"cache_write_5m":0,"cache_write_1h":0}}}}"#
    )
}

fn sse(body: String) -> Response {
    ([("content-type", "text/event-stream")], body).into_response()
}

fn json(body: String) -> Response {
    ([("content-type", "application/json")], body).into_response()
}

fn anthropic_sse(model: &str) -> String {
    let ext = opencode_extension();
    format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_fake01\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"{model}\",\"content\":[],\"usage\":{{\"input_tokens\":{INPUT_TOKENS},\"output_tokens\":1}}}}}}\n\nevent: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\nevent: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"hello\"}}}}\n\nevent: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\nevent: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\",\"stop_sequence\":null}},\"usage\":{{\"input_tokens\":{INPUT_TOKENS},\"output_tokens\":{OUTPUT_TOKENS},{ext}}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
    )
}

fn anthropic_json(model: &str) -> String {
    let ext = opencode_extension();
    format!(
        r#"{{"id":"msg_fake01","type":"message","role":"assistant","model":"{model}","content":[{{"type":"text","text":"hello"}}],"stop_reason":"end_turn","usage":{{"input_tokens":{INPUT_TOKENS},"output_tokens":{OUTPUT_TOKENS},{ext}}}}}"#
    )
}

async fn anthropic_messages(
    State(state): State<Arc<MockState>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let target = uri
        .path_and_query()
        .map(|target| target.as_str())
        .unwrap_or_else(|| uri.path());
    capture(&state, "POST", target, &headers, &body);
    if let Some(injected) = injected(&state, &headers) {
        return injected;
    }
    let model = request_model(&body);
    if wants_stream(&body) {
        sse(anthropic_sse(&model))
    } else {
        json(anthropic_json(&model))
    }
}

fn responses_sse(model: &str) -> String {
    // Codex rejects a bare `response.output_text.delta` with
    // "OutputTextDelta without active item"; the fake therefore emits the
    // item/part lifecycle a real Responses server sends around the delta.
    let ext = opencode_extension();
    format!(
        "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_fake02\",\"object\":\"response\",\"model\":\"{model}\",\"status\":\"in_progress\",\"output\":[]}}}}\n\nevent: response.output_item.added\ndata: {{\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{{\"id\":\"item_1\",\"type\":\"message\",\"status\":\"in_progress\",\"role\":\"assistant\",\"content\":[]}}}}\n\nevent: response.content_part.added\ndata: {{\"type\":\"response.content_part.added\",\"item_id\":\"item_1\",\"output_index\":0,\"content_index\":0,\"part\":{{\"type\":\"output_text\",\"text\":\"\"}}}}\n\nevent: response.output_text.delta\ndata: {{\"type\":\"response.output_text.delta\",\"item_id\":\"item_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"hello\"}}\n\nevent: response.output_text.done\ndata: {{\"type\":\"response.output_text.done\",\"item_id\":\"item_1\",\"output_index\":0,\"content_index\":0,\"text\":\"hello\"}}\n\nevent: response.content_part.done\ndata: {{\"type\":\"response.content_part.done\",\"item_id\":\"item_1\",\"output_index\":0,\"content_index\":0,\"part\":{{\"type\":\"output_text\",\"text\":\"hello\"}}}}\n\nevent: response.output_item.done\ndata: {{\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{{\"id\":\"item_1\",\"type\":\"message\",\"status\":\"completed\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"hello\"}}]}}}}\n\nevent: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"resp_fake02\",\"object\":\"response\",\"model\":\"{model}\",\"status\":\"completed\",\"output\":[{{\"id\":\"item_1\",\"type\":\"message\",\"status\":\"completed\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"hello\"}}]}}],\"usage\":{{\"input_tokens\":{INPUT_TOKENS},\"output_tokens\":{OUTPUT_TOKENS},\"total_tokens\":{TOTAL_TOKENS},{ext}}}}}}}\n\n"
    )
}

async fn openai_responses(
    State(state): State<Arc<MockState>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let target = uri
        .path_and_query()
        .map(|target| target.as_str())
        .unwrap_or_else(|| uri.path());
    capture(&state, "POST", target, &headers, &body);
    if let Some(injected) = injected(&state, &headers) {
        return injected;
    }
    let model = request_model(&body);
    if wants_stream(&body) {
        sse(responses_sse(&model))
    } else {
        let ext = opencode_extension();
        json(format!(
            r#"{{"id":"resp_fake02","object":"response","created_at":1766000000,"model":"{model}","status":"completed","output":[{{"id":"item_1","type":"message","status":"completed","role":"assistant","content":[{{"type":"output_text","text":"hello","annotations":[]}}]}}],"output_text":"hello","usage":{{"input_tokens":{INPUT_TOKENS},"output_tokens":{OUTPUT_TOKENS},"total_tokens":{TOTAL_TOKENS},{ext}}}}}"#
        ))
    }
}

fn chat_completions_sse(model: &str) -> String {
    let ext = opencode_extension();
    let head = format!(
        "data: {{\"id\":\"chatcmpl-fake03\",\"object\":\"chat.completion.chunk\",\"created\":1766000000,\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"\"}},\"finish_reason\":null}}],\"usage\":null}}\n\n"
    );
    let delta = format!(
        "data: {{\"id\":\"chatcmpl-fake03\",\"object\":\"chat.completion.chunk\",\"created\":1766000000,\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"hello\"}},\"finish_reason\":null}}],\"usage\":null}}\n\n"
    );
    let stop = format!(
        "data: {{\"id\":\"chatcmpl-fake03\",\"object\":\"chat.completion.chunk\",\"created\":1766000000,\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}],\"usage\":null}}\n\n"
    );
    let usage = format!(
        "data: {{\"id\":\"chatcmpl-fake03\",\"object\":\"chat.completion.chunk\",\"created\":1766000000,\"model\":\"{model}\",\"choices\":[],\"usage\":{{\"prompt_tokens\":{INPUT_TOKENS},\"completion_tokens\":{OUTPUT_TOKENS},\"total_tokens\":{TOTAL_TOKENS},{ext}}}}}\n\ndata: [DONE]\n\n"
    );
    format!("{head}{delta}{stop}{usage}")
}

async fn chat_completions(
    State(state): State<Arc<MockState>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let target = uri
        .path_and_query()
        .map(|target| target.as_str())
        .unwrap_or_else(|| uri.path());
    capture(&state, "POST", target, &headers, &body);
    if let Some(injected) = injected(&state, &headers) {
        return injected;
    }
    let model = request_model(&body);
    if wants_stream(&body) {
        sse(chat_completions_sse(&model))
    } else {
        let ext = opencode_extension();
        json(format!(
            r#"{{"id":"chatcmpl-fake03","object":"chat.completion","created":1766000000,"model":"{model}","choices":[{{"index":0,"message":{{"role":"assistant","content":"hello"}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":{INPUT_TOKENS},"completion_tokens":{OUTPUT_TOKENS},"total_tokens":17,{ext}}}}}"#
        ))
    }
}

async fn models(State(state): State<Arc<MockState>>, headers: HeaderMap) -> Response {
    capture(&state, "GET", "/v1/models", &headers, &[]);
    // Shape traced from the real service (2026-12): an OpenAI-list envelope
    // whose entries carry models.dev-style cost metadata. muse-large is the
    // free-tier model (zero prices drive free-model detection); deepseek-v4
    // is paid; vision-lite is paid and deliberately left unaliased by the
    // strict-catalog end-to-end harness.
    json(r#"{"object":"list","data":[{"id":"muse-large","object":"model","owned_by":"opencode","name":"Muse Large","cost":{"text":{"input":{"price":0.0},"output":{"price":0.0}}}},{"id":"deepseek-v4","object":"model","owned_by":"opencode","name":"DeepSeek V4","cost":{"text":{"input":{"price":0.27,"cache":{"read":0.07}},"output":{"price":1.1}}}},{"id":"vision-lite","object":"model","owned_by":"opencode","name":"Vision Lite","cost":{"text":{"input":{"price":0.5},"output":{"price":2.0}}}}]}"#.to_owned())
}

async fn usage(State(state): State<Arc<MockState>>, headers: HeaderMap) -> Response {
    capture(&state, "GET", "/v1/usage", &headers, &[]);
    json(r#"{"usage":{"rolling":{"status":"ok","percent":12,"resetsAt":"2099-01-01T00:00:00Z"},"weekly":{"status":"ok","percent":30,"resetsAt":"2099-01-01T00:00:00Z"},"monthly":{"status":"ok","percent":8,"resetsAt":"2099-01-01T00:00:00Z"}}}"#.to_owned())
}
