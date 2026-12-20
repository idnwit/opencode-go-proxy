//! Mock DeepSeek Cloud provider server for end-to-end tests and containerized
//! dev deployments. One implementation serves both in-process test harnesses
//! (`spawn` on an ephemeral loopback port) and standalone binaries.
//!
//! Wire shapes mirror `docs/specs/providers/02-deepseek.md`: path layout
//! without the downstream prefixes, OpenAI-standard usage objects extended
//! with `prompt_cache_hit_tokens`/`prompt_cache_miss_tokens`, the balance
//! endpoint driving the availability lifecycle, and no cost reporting of any
//! kind — cost completion is the proxy adapter's job, so its absence here is
//! part of the contract under test.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};

/// Fixed cache-hit tokens so tests assert exact cost completion.
pub const CACHE_HIT_TOKENS: u64 = 10;
/// Fixed cache-miss tokens.
pub const CACHE_MISS_TOKENS: u64 = 32;
/// Fixed input tokens: hit plus miss, as upstream defines them.
pub(crate) const INPUT_TOKENS: u64 = CACHE_HIT_TOKENS + CACHE_MISS_TOKENS;
/// Fixed output tokens.
pub const OUTPUT_TOKENS: u64 = 7;
/// Fixed reasoning tokens inside the output count.
pub(crate) const REASONING_TOKENS: u64 = 3;
/// Fixed total tokens.
const TOTAL_TOKENS: u64 = INPUT_TOKENS + OUTPUT_TOKENS;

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

/// One captured upstream request: what the proxy actually sent. Unlike the
/// opencode-go mock, every header is retained so tests assert exactly which
/// downstream headers did or did not cross the proxy boundary.
#[derive(Clone, Debug)]
pub struct Capture {
    /// HTTP method.
    pub method: String,
    /// Request path with query string.
    pub path: String,
    /// The exact `authorization` header value, when present.
    pub authorization: Option<String>,
    /// All request headers, lowercased names, in arrival order.
    pub headers: Vec<(String, String)>,
    /// Raw request body bytes.
    pub body: Vec<u8>,
}

impl Capture {
    /// First value of a header by lowercase name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

struct MockState {
    behaviors: HashMap<String, Behavior>,
    available: Mutex<bool>,
    captures: Mutex<Vec<Capture>>,
}

/// A running mock DeepSeek server bound on loopback.
pub struct MockDeepseek {
    url: String,
    state: Arc<MockState>,
}

impl MockDeepseek {
    /// Spawns the mock on a bind address with a per-key behavior table; keys
    /// absent from the table behave as [`Behavior::Valid`]. Tests pass
    /// `"127.0.0.1:0"` for an ephemeral loopback port; containerized dev
    /// deployments pass a fixed bind through the crate's binary target. The
    /// balance starts available.
    pub async fn spawn_on(bind: &str, behaviors: Vec<(String, Behavior)>) -> Self {
        let state = Arc::new(MockState {
            behaviors: behaviors.into_iter().collect(),
            available: Mutex::new(true),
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

    /// The `http://` base URL keys' `config.base_url` should point at.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Every captured request in arrival order.
    pub fn captures(&self) -> Vec<Capture> {
        self.state.captures.lock().expect("captures lock").clone()
    }

    /// Flips the balance availability the next `/user/balance` poll observes:
    /// the in-process equivalent of topping up or draining the account.
    pub fn set_available(&self, available: bool) {
        *self.state.available.lock().expect("available lock") = available;
    }

    fn router(state: Arc<MockState>) -> Router {
        Router::new()
            .route("/chat/completions", post(chat_completions))
            .route("/responses", post(openai_responses))
            .route("/anthropic/v1/messages", post(anthropic_messages))
            .route("/models", get(models))
            .route("/user/balance", get(balance))
            .route("/mock-control/availability", post(control_availability))
            .with_state(state)
    }
}

async fn control_availability(
    State(state): State<Arc<MockState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let available = params.get("value").map(|v| v == "true").unwrap_or(true);
    *state.available.lock().expect("available lock") = available;
    axum::Json(serde_json::json!({"available": available})).into_response()
}

fn capture(state: &MockState, method: &str, path: &str, headers: &HeaderMap, body: &[u8]) {
    let all = headers
        .iter()
        .filter_map(|(name, value)| {
            Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
        })
        .collect();
    state.captures.lock().expect("captures lock").push(Capture {
        method: method.to_owned(),
        path: path.to_owned(),
        authorization: headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned),
        headers: all,
        body: body.to_vec(),
    });
}

/// Behavior decisions key on the exact bearer credential so a test picks
/// failover scenarios purely through key material.
fn injected(state: &MockState, headers: &HeaderMap) -> Option<Response> {
    let key = headers
        .get("authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")?;
    let behavior = state.behaviors.get(key).copied().unwrap_or(Behavior::Valid);
    let (status, kind) = match behavior {
        Behavior::Valid => return None,
        Behavior::Always429 => (StatusCode::TOO_MANY_REQUESTS, "rate_limit_error"),
        Behavior::Always500 => (StatusCode::INTERNAL_SERVER_ERROR, "api_error"),
    };
    let body = format!(
        r#"{{"error":{{"message":"injected upstream failure","type":"{kind}","code":"{kind}"}}}}"#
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

fn sse(body: String) -> Response {
    ([("content-type", "text/event-stream")], body).into_response()
}

fn json(body: String) -> Response {
    ([("content-type", "application/json")], body).into_response()
}

/// DeepSeek chat-completions usage: OpenAI baseline plus the top-level cache
/// split and the mirrored token details, per the provider spec. No cost field
/// exists anywhere in this provider's wire format.
fn chat_usage() -> String {
    format!(
        r#"{{"prompt_tokens":{INPUT_TOKENS},"completion_tokens":{OUTPUT_TOKENS},"total_tokens":{TOTAL_TOKENS},"prompt_cache_hit_tokens":{CACHE_HIT_TOKENS},"prompt_cache_miss_tokens":{CACHE_MISS_TOKENS},"prompt_tokens_details":{{"cached_tokens":{CACHE_HIT_TOKENS}}},"completion_tokens_details":{{"reasoning_tokens":{REASONING_TOKENS}}}}}"#
    )
}

fn chat_chunk(model: &str, delta: &str, finish: bool, usage: Option<&str>) -> String {
    let finish_reason = if finish { r#""stop""# } else { "null" };
    let usage = usage.unwrap_or("null");
    format!(
        r#"{{"id":"chatcmpl-mock01","object":"chat.completion.chunk","created":1766000000,"model":"{model}","system_fingerprint":"73542ed2c8053d571c85d712aa4ac397","choices":[{{"index":0,"delta":{{{delta}}},"finish_reason":{finish_reason}}}],"usage":{usage}}}"#
    )
}

fn chat_completions_sse(model: &str) -> String {
    // Per the provider spec the final chunk — the one carrying finish_reason —
    // always carries the full usage; earlier chunks carry null.
    let head = chat_chunk(model, r#""role":"assistant","content":"""#, false, None);
    let delta = chat_chunk(model, r#""content":"hello""#, false, None);
    let stop = chat_chunk(model, "", true, Some(&chat_usage()));
    format!("data: {head}\n\ndata: {delta}\n\ndata: {stop}\n\ndata: [DONE]\n\n")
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
        json(format!(
            r#"{{"id":"chatcmpl-mock01","object":"chat.completion","created":1766000000,"model":"{model}","system_fingerprint":"73542ed2c8053d571c85d712aa4ac397","choices":[{{"index":0,"message":{{"role":"assistant","content":"hello"}},"finish_reason":"stop"}}],"usage":{}}}"#,
            chat_usage()
        ))
    }
}

fn responses_usage() -> String {
    format!(
        r#"{{"input_tokens":{INPUT_TOKENS},"output_tokens":{OUTPUT_TOKENS},"total_tokens":{TOTAL_TOKENS},"input_tokens_details":{{"cached_tokens":{CACHE_HIT_TOKENS}}},"output_tokens_details":{{"reasoning_tokens":{REASONING_TOKENS}}}}}"#
    )
}

fn responses_sse(model: &str) -> String {
    let usage = responses_usage();
    format!(
        "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_mock02\",\"object\":\"response\",\"model\":\"{model}\",\"status\":\"in_progress\",\"output\":[]}}}}\n\nevent: response.output_item.added\ndata: {{\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{{\"id\":\"item_1\",\"type\":\"message\",\"status\":\"in_progress\",\"role\":\"assistant\",\"content\":[]}}}}\n\nevent: response.output_text.delta\ndata: {{\"type\":\"response.output_text.delta\",\"item_id\":\"item_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"hello\"}}\n\nevent: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"resp_mock02\",\"object\":\"response\",\"model\":\"{model}\",\"status\":\"completed\",\"output\":[],\"usage\":{usage}}}}}\n\n"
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
        json(format!(
            r#"{{"id":"resp_mock02","object":"response","created_at":1766000000,"model":"{model}","status":"completed","output":[],"usage":{}}}"#,
            responses_usage()
        ))
    }
}

fn anthropic_usage() -> String {
    format!(
        r#"{{"input_tokens":{CACHE_MISS_TOKENS},"output_tokens":{OUTPUT_TOKENS},"cache_read_input_tokens":{CACHE_HIT_TOKENS},"cache_creation_input_tokens":0,"service_tier":"standard","output_tokens_details":{{"thinking_tokens":{REASONING_TOKENS}}}}}"#
    )
}

fn anthropic_sse(model: &str) -> String {
    let usage = anthropic_usage();
    format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_mock03\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"{model}\",\"content\":[],\"usage\":{{\"input_tokens\":{CACHE_MISS_TOKENS},\"output_tokens\":1}}}}}}\n\nevent: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\nevent: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"hello\"}}}}\n\nevent: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\nevent: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\",\"stop_sequence\":null}},\"usage\":{usage}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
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
        json(format!(
            r#"{{"id":"msg_mock03","type":"message","role":"assistant","model":"{model}","content":[{{"type":"text","text":"hello"}}],"stop_reason":"end_turn","usage":{}}}"#,
            anthropic_usage()
        ))
    }
}

async fn models(State(state): State<Arc<MockState>>, headers: HeaderMap) -> Response {
    capture(&state, "GET", "/models", &headers, &[]);
    json(r#"{"object":"list","data":[{"id":"deepseek-flash","object":"model","owned_by":"deepseek"},{"id":"deepseek-v4-pro","object":"model","owned_by":"deepseek"}]}"#.to_owned())
}

async fn balance(State(state): State<Arc<MockState>>, headers: HeaderMap) -> Response {
    capture(&state, "GET", "/user/balance", &headers, &[]);
    let available = *state.available.lock().expect("available lock");
    let total = if available { "12.50" } else { "0.00" };
    json(format!(
        r#"{{"is_available":{available},"balance_infos":[{{"currency":"USD","total_balance":"{total}","granted_balance":"0.00","topped_up_balance":"{total}"}}]}}"#
    ))
}
