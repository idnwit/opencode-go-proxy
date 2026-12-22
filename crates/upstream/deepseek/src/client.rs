// roadmap: RM-A6
//! The DeepSeek upstream client: bearer auth on every protocol family, no
//! session semantics, no meter endpoints.
//!
//! Wire behavior follows `docs/specs/providers/02-deepseek.md`:
//! - paths arrive already mapped by the provider ingress chain — the client
//!   concatenates base URL and path without further interpretation;
//! - downstream session headers are meaningless upstream and are dropped
//!   here as a second line of defense, never forwarded;
//! - `GET /models` passes through byte-identical; there are no quota meter
//!   endpoints, so `usage` always yields an empty meter set and
//!   `free_models` an empty set.

use std::collections::HashSet;
use std::time::Duration;

use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamHeader,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};
use ocp_upstream_http::{
    bearer_value, build_client, catalog_from_json, chained_user_agent, endpoint_url,
    finish_headers, is_valid_user_agent, normalize_base_url, pass_through_headers,
    read_bounded_body, read_bounded_meter_body, response_head, send,
};
use reqwest::header::AUTHORIZATION;

use crate::DeepSeekExchange;
use crate::error::classify_error_status;

/// Total request timeout for the non-streaming `GET /models` endpoint.
/// Inference streams carry no total timeout: response streams are long-lived.
const CATALOG_ENDPOINT_TIMEOUT: Duration = Duration::from_secs(30);

/// Headers the adapter always manages and never accepts from pass-through.
///
/// `x-opencode-session` appears here without ever being injected: session
/// headers are an opencode-go concept, and forwarding downstream session
/// structure to DeepSeek would leak client state for zero benefit
/// (`docs/specs/providers/02-deepseek.md` header rule 2). Native agent
/// session headers are unknown to this adapter and pass through like any
/// other unrecognized header — they carry no opencode-specific meaning.
const MANAGED_HEADERS: [&str; 4] = [
    "authorization",
    "x-api-key",
    "x-opencode-session",
    "user-agent",
];

/// Maps downstream endpoint paths to the provider's v1-less upstream paths,
/// per `docs/specs/providers/02-deepseek.md` path mapping. Unrecognized
/// paths pass through unchanged and fail upstream as they would anywhere.
pub(crate) fn map_downstream_path(path: &str) -> &str {
    match path {
        "/openai/v1/chat/completions" => "/chat/completions",
        "/openai/v1/responses" => "/responses",
        "/anthropic/v1/messages" => "/anthropic/v1/messages",
        "/openai/v1/models" => "/models",
        other => other,
    }
}

/// Static DeepSeek client configuration.
pub struct DeepSeekConfig {
    base_url: String,
    user_agent: String,
}

impl DeepSeekConfig {
    /// The default production base URL of `docs/specs/providers/02-deepseek.md`.
    pub const DEFAULT_BASE_URL: &'static str = "https://api.deepseek.com";

    /// Creates validated client configuration. Validation is structural
    /// only, matching the reference adapter's rules.
    pub fn new(base_url: String, user_agent: String) -> Result<Self, DeepSeekConfigError> {
        let base_url = normalize_base_url(&base_url).ok_or(DeepSeekConfigError::InvalidBaseUrl)?;
        if !is_valid_user_agent(&user_agent) {
            return Err(DeepSeekConfigError::InvalidUserAgent);
        }
        Ok(Self {
            base_url,
            user_agent,
        })
    }

    /// Returns the upstream base URL.
    fn base_url(&self) -> &str {
        &self.base_url
    }
    /// Returns the proxy user-agent prefix.
    fn user_agent(&self) -> &str {
        &self.user_agent
    }
}

/// Configuration failures for the DeepSeek adapter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeepSeekConfigError {
    /// The base URL is not a valid HTTP(S) URL.
    InvalidBaseUrl,
    /// The user agent is empty or invalid.
    InvalidUserAgent,
    /// The HTTP transport could not be initialized.
    TransportInit,
}

/// Concrete DeepSeek upstream client.
pub struct DeepSeekClient {
    config: DeepSeekConfig,
    price_list: crate::price::PriceList,
    http: reqwest::Client,
}

impl DeepSeekClient {
    /// Creates a client handle; no network connection is opened eagerly.
    /// The price list is the key's merged rate card: published prices plus
    /// configured overrides, shared with cost completion so display and
    /// metering can never diverge.
    pub fn new(
        config: DeepSeekConfig,
        price_list: crate::price::PriceList,
    ) -> Result<Self, DeepSeekConfigError> {
        let http = build_client().map_err(|_| DeepSeekConfigError::TransportInit)?;
        Ok(Self {
            config,
            price_list,
            http,
        })
    }

    fn endpoint(&self, path: &str) -> String {
        endpoint_url(self.config.base_url(), path, map_downstream_path)
    }

    /// Applies wire headers per `docs/specs/providers/02-deepseek.md`: the
    /// bearer credential and chained user agent win over any same-named
    /// pass-through header; session headers are dropped, never injected.
    fn apply_headers(
        builder: reqwest::RequestBuilder,
        headers: &[UpstreamHeader],
        user_agent: &str,
        credential: &UpstreamCredential,
    ) -> Result<reqwest::RequestBuilder, UpstreamError> {
        let mut map = pass_through_headers(headers, &MANAGED_HEADERS)?;
        map.insert(AUTHORIZATION, bearer_value(credential)?);
        finish_headers(&mut map, user_agent)?;
        Ok(builder.headers(map))
    }
}

impl UpstreamClient for DeepSeekClient {
    fn priced_models(
        &self,
        _credential: &UpstreamCredential,
        catalog_bytes: &[u8],
    ) -> Vec<ocp_upstream_contract::PricedModel> {
        crate::priced::priced_models(catalog_bytes, &self.price_list)
    }

    type Exchange = DeepSeekExchange;

    async fn open_exchange(
        &self,
        request: UpstreamRequest,
        credential: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        let builder = self
            .http
            .post(self.endpoint(request.path()))
            .body(request.body().to_vec());
        let agent = chained_user_agent(self.config.user_agent(), &request);
        let builder = Self::apply_headers(builder, request.headers(), &agent, credential)?;
        let mut response = send(builder).await?;
        let status = response.status().as_u16();
        // Failover-relevant statuses become errors before the first byte so
        // the key pool never streams bytes from two keys.
        if matches!(status, 401 | 403 | 429 | 500..=599) {
            let _body = read_bounded_body(&mut response).await;
            if let Some(error) = classify_error_status(status) {
                return Err(error);
            }
        }
        let head = response_head(&response);
        Ok((head, DeepSeekExchange::new(response)))
    }

    async fn model_catalog(
        &self,
        credential: &UpstreamCredential,
    ) -> Result<ModelCatalog, UpstreamError> {
        let builder = self
            .http
            .get(self.endpoint("/models"))
            .timeout(CATALOG_ENDPOINT_TIMEOUT);
        let builder = Self::apply_headers(builder, &[], self.config.user_agent(), credential)?;
        let mut response = send(builder).await?;
        let status = response.status().as_u16();
        if !(200..=299).contains(&status) {
            let _body = read_bounded_body(&mut response).await;
            return Err(classify_error_status(status).unwrap_or(UpstreamError::MalformedResponse));
        }
        let bytes = read_bounded_meter_body(&mut response).await?;
        catalog_from_json(bytes)
    }

    async fn usage(&self, credential: &UpstreamCredential) -> Result<UpstreamUsage, UpstreamError> {
        // DeepSeek exposes no rolling quota meters — only a balance endpoint
        // the pool never reads (`docs/specs/providers/02-deepseek.md` balance
        // rule 2). The meterless snapshot keeps keys meter-eligible.
        let builder = self
            .http
            .get(self.endpoint("/user/balance"))
            .timeout(CATALOG_ENDPOINT_TIMEOUT);
        let builder = Self::apply_headers(builder, &[], self.config.user_agent(), credential)?;
        let mut response = send(builder).await?;
        let status = response.status().as_u16();
        if !(200..=299).contains(&status) {
            return Err(classify_error_status(status).unwrap_or(UpstreamError::MalformedResponse));
        }
        let bytes = read_bounded_meter_body(&mut response).await?;
        parse_balance(&bytes)
    }

    async fn free_models(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<HashSet<String>, UpstreamError> {
        // DeepSeek has no free tier (`docs/specs/providers/02-deepseek.md`
        // catalog rule 1): the empty set is the truthful answer.
        Ok(HashSet::new())
    }
}

#[derive(serde::Deserialize)]
struct BalanceResponse {
    is_available: bool,
    balance_infos: Vec<BalanceInfo>,
}

#[derive(serde::Deserialize)]
struct BalanceInfo {
    currency: String,
    total_balance: String,
}

pub(crate) fn parse_balance(bytes: &[u8]) -> Result<UpstreamUsage, UpstreamError> {
    let response: BalanceResponse =
        serde_json::from_slice(bytes).map_err(|_| UpstreamError::MalformedResponse)?;
    if response.balance_infos.iter().any(|info| {
        !matches!(info.currency.as_str(), "USD" | "CNY")
            || info.total_balance.len() > 64
            || crate::decimal::Decimal::parse(
                info.total_balance
                    .strip_prefix('-')
                    .unwrap_or(&info.total_balance),
            )
            .is_none()
    }) {
        return Err(UpstreamError::MalformedResponse);
    }
    Ok(UpstreamUsage::new(None, None, None).with_availability(
        ocp_upstream_contract::UpstreamAvailability {
            available: response.is_available,
            balances: response
                .balance_infos
                .into_iter()
                .map(|info| (info.currency, info.total_balance))
                .collect(),
        },
    ))
}
