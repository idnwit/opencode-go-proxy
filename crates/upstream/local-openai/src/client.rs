// roadmap: RM-B4
//! The local OpenAI-compatible upstream client: unauthenticated native Chat
//! Completions plus adapter-owned Responses/Anthropic translation.
//!
//! Wire behavior follows `docs/specs/providers/03-local-openai.md`:
//! - every inference family targets upstream `/v1/chat/completions`; native
//!   chat bodies pass through, the other families translate first;
//! - placeholder pool credentials, downstream authorization-like headers,
//!   and session headers never cross the upstream boundary;
//! - `GET /v1/models` passes through byte-identical; there are no quota,
//!   balance, cost, or free-tier endpoints.

use std::collections::HashSet;
use std::time::Duration;

use ocp_pipeline_core::ProtocolFamily;
use ocp_pipeline_translate::{
    ChatStreamTranslator, chat_error_to_protocol, request_to_chat_completions,
};
use ocp_upstream_contract::{
    ModelCatalog, PricedModel, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamHeader,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};
use ocp_upstream_http::{
    RawExchange, build_client, catalog_from_json, chained_user_agent, endpoint_url, finish_headers,
    is_valid_user_agent, normalize_base_url, pass_through_headers, read_bounded_body,
    read_bounded_meter_body, response_head, send,
};

use crate::LocalOpenAiExchange;
use crate::error::classify_error_status;
use crate::exchange::TranslatingExchange;

/// Total request timeout for the non-streaming `GET /v1/models` endpoint.
/// Inference streams carry no total timeout: response streams are long-lived.
const CATALOG_ENDPOINT_TIMEOUT: Duration = Duration::from_secs(30);

/// Headers the adapter always manages and never accepts from pass-through.
/// The local server is unauthenticated, so unlike credential-bearing
/// providers `authorization` is never re-injected here.
const MANAGED_HEADERS: [&str; 4] = [
    "authorization",
    "x-api-key",
    "x-opencode-session",
    "user-agent",
];

/// Maps downstream endpoint paths to the provider-native upstream paths.
/// Both translated inference families intentionally converge on Chat
/// Completions (`docs/specs/core/09-protocol-translation.md`).
pub(crate) fn map_downstream_path(path: &str) -> &str {
    match path {
        "/openai/v1/chat/completions" | "/openai/v1/responses" | "/anthropic/v1/messages" => {
            "/v1/chat/completions"
        }
        "/openai/v1/models" => "/v1/models",
        other => other,
    }
}

fn protocol_for_path(path: &str) -> Option<ProtocolFamily> {
    match path.split('?').next().unwrap_or(path) {
        "/openai/v1/chat/completions" => Some(ProtocolFamily::OpenAiChatCompletions),
        "/openai/v1/responses" => Some(ProtocolFamily::OpenAiResponses),
        "/anthropic/v1/messages" => Some(ProtocolFamily::AnthropicMessages),
        _ => None,
    }
}

/// Static local-openai client configuration.
pub struct LocalOpenAiConfig {
    base_url: String,
    user_agent: String,
}

impl LocalOpenAiConfig {
    /// Generic local default; deployments normally override it per key or
    /// through the proxy's provider environment variable.
    pub const DEFAULT_BASE_URL: &'static str = "http://127.0.0.1:8009";

    /// Creates validated client configuration. Validation is structural
    /// only: local deployments commonly use cleartext HTTP on trusted networks.
    pub fn new(base_url: String, user_agent: String) -> Result<Self, LocalOpenAiConfigError> {
        let base_url =
            normalize_base_url(&base_url).ok_or(LocalOpenAiConfigError::InvalidBaseUrl)?;
        if !is_valid_user_agent(&user_agent) {
            return Err(LocalOpenAiConfigError::InvalidUserAgent);
        }
        Ok(Self {
            base_url,
            user_agent,
        })
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }
    fn user_agent(&self) -> &str {
        &self.user_agent
    }
}

/// Configuration failures for the local-openai adapter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LocalOpenAiConfigError {
    /// The base URL is not a valid HTTP(S) URL.
    InvalidBaseUrl,
    /// The user agent is empty or invalid.
    InvalidUserAgent,
    /// The HTTP transport could not be initialized.
    TransportInit,
}

/// Concrete local OpenAI-compatible upstream client.
pub struct LocalOpenAiClient {
    config: LocalOpenAiConfig,
    http: reqwest::Client,
}

impl LocalOpenAiClient {
    /// Creates a client handle; no network connection is opened eagerly.
    pub fn new(config: LocalOpenAiConfig) -> Result<Self, LocalOpenAiConfigError> {
        let http = build_client().map_err(|_| LocalOpenAiConfigError::TransportInit)?;
        Ok(Self { config, http })
    }

    fn endpoint(&self, path: &str) -> String {
        endpoint_url(self.config.base_url(), path, map_downstream_path)
    }

    /// Applies wire headers per the provider spec: no credential is ever
    /// injected, auth-like and session headers are dropped, and only the
    /// chained user agent is adapter-managed.
    fn apply_headers(
        builder: reqwest::RequestBuilder,
        headers: &[UpstreamHeader],
        user_agent: &str,
    ) -> Result<reqwest::RequestBuilder, UpstreamError> {
        let mut map = pass_through_headers(headers, &MANAGED_HEADERS)?;
        finish_headers(&mut map, user_agent)?;
        Ok(builder.headers(map))
    }
}

impl LocalOpenAiClient {
    async fn send_inference(
        &self,
        request: &UpstreamRequest,
        body: Vec<u8>,
    ) -> Result<reqwest::Response, UpstreamError> {
        let builder = self.http.post(self.endpoint(request.path())).body(body);
        let agent = chained_user_agent(self.config.user_agent(), request);
        let builder = Self::apply_headers(builder, request.headers(), &agent)?;
        let mut response = send(builder).await?;
        let status = response.status().as_u16();
        if matches!(status, 401 | 403 | 429 | 500..=599) {
            let _body = read_bounded_body(&mut response).await;
            if let Some(error) = classify_error_status(status) {
                return Err(error);
            }
        }
        Ok(response)
    }
}

fn is_sse_response(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("text/event-stream"))
}

fn exchange_for_response(
    response: reqwest::Response,
    protocol: Option<ProtocolFamily>,
    translated: bool,
    status: u16,
    streaming: bool,
    request_body: &[u8],
) -> LocalOpenAiExchange {
    if !(translated && (200..=299).contains(&status)) {
        return LocalOpenAiExchange::Raw(RawExchange::new(response));
    }
    let protocol = protocol.expect("translated implies a downstream protocol");
    LocalOpenAiExchange::Translating(Box::new(TranslatingExchange::new(
        response,
        ChatStreamTranslator::new(protocol, streaming).with_request_body(request_body),
    )))
}

impl UpstreamClient for LocalOpenAiClient {
    fn priced_models(
        &self,
        _credential: &UpstreamCredential,
        catalog_bytes: &[u8],
    ) -> Vec<PricedModel> {
        priced_models(catalog_bytes)
    }

    type Exchange = LocalOpenAiExchange;

    async fn open_exchange(
        &self,
        request: UpstreamRequest,
        _credential: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        let protocol = protocol_for_path(request.path());
        let mut translated = false;
        let body = match protocol {
            Some(
                protocol @ (ProtocolFamily::OpenAiResponses | ProtocolFamily::AnthropicMessages),
            ) => match request_to_chat_completions(protocol, request.body()) {
                Ok(translated_body) => {
                    translated = true;
                    translated_body
                }
                Err(error) => return Ok(invalid_translation_exchange(protocol, error)),
            },
            _ => request.body().to_vec(),
        };
        let mut response = self.send_inference(&request, body).await?;
        let status = response.status().as_u16();
        let streaming = is_sse_response(&response);
        let head = response_head(&response);
        if translated && (400..=499).contains(&status) {
            let bytes = read_bounded_body(&mut response).await;
            let body = protocol
                .map(|protocol| chat_error_to_protocol(protocol, &bytes))
                .unwrap_or(bytes);
            return Ok((
                strip_content_length(head),
                LocalOpenAiExchange::Canned(Some(body)),
            ));
        }
        let exchange = exchange_for_response(
            response,
            protocol,
            translated,
            status,
            streaming,
            request.body(),
        );
        let head = if translated {
            strip_content_length(head)
        } else {
            head
        };
        Ok((head, exchange))
    }

    async fn model_catalog(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<ModelCatalog, UpstreamError> {
        let builder = self
            .http
            .get(self.endpoint("/v1/models"))
            .timeout(CATALOG_ENDPOINT_TIMEOUT);
        let builder = Self::apply_headers(builder, &[], self.config.user_agent())?;
        let mut response = send(builder).await?;
        let status = response.status().as_u16();
        if !(200..=299).contains(&status) {
            let _body = read_bounded_body(&mut response).await;
            return Err(classify_error_status(status).unwrap_or(UpstreamError::MalformedResponse));
        }
        let bytes = read_bounded_meter_body(&mut response).await?;
        catalog_from_json(bytes)
    }

    async fn usage(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<UpstreamUsage, UpstreamError> {
        // No quota or balance API exists. Health is operational readiness,
        // not billing availability evidence (`03-local-openai.md`).
        Ok(UpstreamUsage::new(None, None, None))
    }

    async fn free_models(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<HashSet<String>, UpstreamError> {
        Ok(HashSet::new())
    }
}

fn priced_models(body: &[u8]) -> Vec<PricedModel> {
    let Ok(envelope) = serde_json::from_slice::<serde_json::Value>(body) else {
        return Vec::new();
    };
    envelope["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            Some(PricedModel::new(
                model["id"].as_str()?.to_owned(),
                model["name"].as_str().map(str::to_owned),
                None,
            ))
        })
        .collect()
}

fn strip_content_length(head: UpstreamResponseHead) -> UpstreamResponseHead {
    UpstreamResponseHead::new(
        head.status(),
        head.headers()
            .iter()
            .filter(|header| !header.name().eq_ignore_ascii_case("content-length"))
            .map(|header| UpstreamHeader::new(header.name().to_owned(), header.value().to_owned()))
            .collect(),
    )
}

fn invalid_translation_exchange(
    protocol: ProtocolFamily,
    error: ocp_pipeline_translate::TranslateError,
) -> (UpstreamResponseHead, LocalOpenAiExchange) {
    let body = format!(
        r#"{{"error":{{"message":"request cannot be translated to provider-native chat completions","type":"invalid_request_error","code":"{}"}}}}"#,
        error.code()
    );
    let body = chat_error_to_protocol(protocol, body.as_bytes());
    let head = UpstreamResponseHead::new(
        400,
        vec![UpstreamHeader::new(
            "content-type".to_owned(),
            "application/json".to_owned(),
        )],
    );
    (head, LocalOpenAiExchange::Canned(Some(body)))
}
