//! Mock local ninfer-rs/OpenAI-compatible provider server for end-to-end
//! tests and containerized dev deployments.
//!
//! Wire shapes mirror `docs/specs/providers/03-local-openai.md`: `/v1`
//! paths, no authentication, Chat Completions only, usage on the finish
//! chunk plus the final empty-choices chunk when requested, catalog extensions,
//! and no cost reporting.
//! Because the provider is honestly unauthenticated, injected behavior is a
//! global control surface rather than keyed on bearer material that must
//! never reach the wire.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use parking_lot::Mutex;

/// Fixed cache-read tokens reported through `prompt_tokens_details`.
pub const CACHE_READ_TOKENS: u64 = 10;
/// Fixed total prompt tokens.
pub const INPUT_TOKENS: u64 = 42;
/// Fixed output tokens.
pub const OUTPUT_TOKENS: u64 = 7;
/// Fixed reasoning tokens inside output.
pub const REASONING_TOKENS: u64 = 3;
const TOTAL_TOKENS: u64 = INPUT_TOKENS + OUTPUT_TOKENS;

/// Globally injected upstream behavior.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Behavior {
    /// Serve protocol-correct success responses.
    Valid,
    /// Every inference request fails 429 before any byte.
    Always429,
    /// Every inference request fails 500 before any byte.
    Always500,
}

/// One captured upstream request.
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
    behavior: Mutex<Behavior>,
    captures: Mutex<Vec<Capture>>,
}

/// A running mock local-openai server bound on loopback.
pub struct MockLocalOpenAi {
    url: String,
    state: Arc<MockState>,
}

impl MockLocalOpenAi {
    /// Spawns the mock. Tests pass `"127.0.0.1:0"` for an ephemeral port;
    /// containerized dev deployments pass a fixed bind through the binary.
    pub async fn spawn_on(bind: &str) -> Self {
        let state = Arc::new(MockState {
            behavior: Mutex::new(Behavior::Valid),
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
        self.state.captures.lock().clone()
    }

    /// Replaces the globally injected behavior.
    pub fn set_behavior(&self, behavior: Behavior) {
        *self.state.behavior.lock() = behavior;
    }

    fn router(state: Arc<MockState>) -> Router {
        Router::new()
            .route("/v1/chat/completions", post(chat_completions))
            .route("/v1/models", get(models))
            .route("/health", get(health))
            .route("/mock-control/behavior", post(control_behavior))
            .with_state(state)
    }
}

async fn control_behavior(
    State(state): State<Arc<MockState>>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let behavior = match params.get("value").map(String::as_str) {
        Some("429") => Behavior::Always429,
        Some("500") => Behavior::Always500,
        _ => Behavior::Valid,
    };
    *state.behavior.lock() = behavior;
    axum::Json(serde_json::json!({"behavior": format!("{behavior:?}")})).into_response()
}

fn capture(state: &MockState, method: &str, path: &str, headers: &HeaderMap, body: &[u8]) {
    let all = headers
        .iter()
        .filter_map(|(name, value)| {
            Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
        })
        .collect();
    state.captures.lock().push(Capture {
        method: method.to_owned(),
        path: path.to_owned(),
        authorization: headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned),
        headers: all,
        body: body.to_vec(),
    })
}

fn injected(state: &MockState) -> Option<Response> {
    let (status, kind) = match *state.behavior.lock() {
        Behavior::Valid => return None,
        Behavior::Always429 => (StatusCode::TOO_MANY_REQUESTS, "rate_limit_error"),
        Behavior::Always500 => (StatusCode::INTERNAL_SERVER_ERROR, "api_error"),
    };
    let body = format!(r#"{{"error":{{"message":"injected upstream failure","type":"{kind}"}}}}"#);
    Some((status, [("content-type", "application/json")], body).into_response())
}

fn request_json(body: &[u8]) -> serde_json::Value {
    serde_json::from_slice(body).unwrap_or_else(|_| serde_json::json!({}))
}

fn sse(body: String) -> Response {
    ([("content-type", "text/event-stream")], body).into_response()
}

fn json(body: String) -> Response {
    ([("content-type", "application/json")], body).into_response()
}

fn chat_usage() -> String {
    format!(
        r#"{{"prompt_tokens":{INPUT_TOKENS},"completion_tokens":{OUTPUT_TOKENS},"total_tokens":{TOTAL_TOKENS},"prompt_tokens_details":{{"cached_tokens":{CACHE_READ_TOKENS}}},"completion_tokens_details":{{"reasoning_tokens":{REASONING_TOKENS}}}}}"#
    )
}

fn chat_chunk(
    model: &str,
    delta: &str,
    finish: bool,
    usage: Option<&str>,
    empty_choices: bool,
) -> String {
    let finish_reason = if finish { r#""stop""# } else { "null" };
    let usage = usage.unwrap_or("null");
    let choices = if empty_choices {
        "[]".to_owned()
    } else {
        format!(r#"[{{"index":0,"delta":{{{delta}}},"finish_reason":{finish_reason}}}]"#)
    };
    format!(
        r#"{{"id":"chatcmpl-local01","object":"chat.completion.chunk","created":1766000000,"model":"{model}","choices":{choices},"usage":{usage}}}"#
    )
}

fn chat_completions_sse(model: &str, include_usage: bool) -> String {
    let head = chat_chunk(model, r#""role":"assistant""#, false, None, false);
    let reasoning = chat_chunk(
        model,
        r#""reasoning_content":"thinking""#,
        false,
        None,
        false,
    );
    let delta = chat_chunk(model, r#""content":"hello""#, false, None, false);
    let stop_usage = include_usage.then(chat_usage);
    let stop = chat_chunk(model, "", true, stop_usage.as_deref(), false);
    let usage = if include_usage {
        let chunk = chat_chunk(model, "", false, Some(&chat_usage()), true);
        format!("data: {chunk}\n\n")
    } else {
        String::new()
    };
    format!(
        "data: {head}\n\ndata: {reasoning}\n\ndata: {delta}\n\ndata: {stop}\n\n{usage}data: [DONE]\n\n"
    )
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
    if let Some(injected) = injected(&state) {
        return injected;
    }
    let request = request_json(&body);
    let model = request
        .get("model")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("default");
    if model == "missing" {
        return (
            StatusCode::NOT_FOUND,
            [("content-type", "application/json")],
            r#"{"error":{"message":"unknown model","type":"invalid_request_error"}}"#,
        )
            .into_response();
    }
    let stream = request
        .get("stream")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if stream {
        let include_usage = request
            .get("stream_options")
            .and_then(|v| v.get("include_usage"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        sse(chat_completions_sse(model, include_usage))
    } else {
        json(format!(
            r#"{{"id":"chatcmpl-local01","object":"chat.completion","created":1766000000,"model":"{model}","choices":[{{"index":0,"message":{{"role":"assistant","content":"hello","reasoning_content":"thinking"}},"finish_reason":"stop"}}],"usage":{},"timings":{{"queue_seconds":0.0,"prefill_seconds":0.1,"decode_seconds":0.2}}}}"#,
            chat_usage()
        ))
    }
}

async fn models(State(state): State<Arc<MockState>>, headers: HeaderMap) -> Response {
    capture(&state, "GET", "/v1/models", &headers, &[]);
    json(r#"{"object":"list","data":[{"id":"meta-models/Muse-Glimmer-1.5-30B-NVFP4","object":"model","context_length":4096,"max_draft_depth":15,"reasoning_efforts":["low","medium","high"],"input_modalities":["text","audio"],"audio_enhance":true}]}"#.to_owned())
}

async fn health() -> Response {
    json(r#"{"ready":true,"lanes":1,"queue":0}"#.to_owned())
}
