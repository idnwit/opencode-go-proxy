#![doc = include_str!("../README.md")]

pub mod catalog;
mod error;
mod exchange;
mod time;
mod usage;
mod usage_ext;

use std::collections::HashSet;
use std::time::Duration;

use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamHeader,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};
use ocp_upstream_http::{
    bearer_value, build_client, catalog_from_json, chained_user_agent, finish_headers,
    is_valid_user_agent, normalize_base_url, pass_through_headers, read_bounded_body,
    read_bounded_meter_body, response_head, send,
};
use reqwest::header::{AUTHORIZATION, HeaderValue};

pub use exchange::OpenCodeGoExchange;
pub use usage_ext::OpenCodeGoUsageExtension;

use crate::error::classify_error_status;

/// Total request timeout for the non-streaming `GET /v1/models` and
/// `GET /v1/usage` endpoints (docs/specs/providers/01-opencode-go.md).
/// Inference streams carry no total timeout: response streams are long-lived.
const METER_ENDPOINT_TIMEOUT: Duration = Duration::from_secs(30);

/// Static opencode-go client configuration.
pub struct OpenCodeGoConfig {
    base_url: String,
    user_agent: String,
}

impl OpenCodeGoConfig {
    /// Creates validated client configuration.
    ///
    /// Validation is structural only: `http` and `https` are both accepted
    /// because transport security is the deployer's concern (TLS
    /// termination, private networks), not config enforcement. Userinfo,
    /// query, and fragment components never belong in a service base URL.
    pub fn new(base_url: String, user_agent: String) -> Result<Self, OpenCodeGoConfigError> {
        let base_url =
            normalize_base_url(&base_url).ok_or(OpenCodeGoConfigError::InvalidBaseUrl)?;
        if !is_valid_user_agent(&user_agent) {
            return Err(OpenCodeGoConfigError::InvalidUserAgent);
        }
        Ok(Self {
            base_url,
            user_agent,
        })
    }

    /// Returns the upstream base URL.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }
    /// Returns the proxy user-agent prefix.
    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }
}

/// Configuration failures for the opencode-go adapter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OpenCodeGoConfigError {
    /// The base URL is not a valid HTTPS URL.
    InvalidBaseUrl,
    /// The user agent is empty.
    InvalidUserAgent,
    /// The HTTP transport could not be initialized.
    TransportInit,
}

/// Concrete opencode-go upstream client.
pub struct OpenCodeGoClient {
    config: OpenCodeGoConfig,
    http: reqwest::Client,
}

impl OpenCodeGoClient {
    /// Creates a client handle; no network connection is opened eagerly.
    pub fn new(config: OpenCodeGoConfig) -> Result<Self, OpenCodeGoConfigError> {
        let http = build_client().map_err(|_| OpenCodeGoConfigError::TransportInit)?;
        Ok(Self { config, http })
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{}", self.config.base_url(), path)
    }

    /// Applies the wire headers required by docs/specs/providers/01-opencode-go.md:
    /// bearer credential, session id, and chained user agent. Adapter-managed
    /// headers win over any same-named pass-through header.
    fn apply_headers(
        builder: reqwest::RequestBuilder,
        headers: &[UpstreamHeader],
        session_id: Option<&str>,
        user_agent: &str,
        credential: &UpstreamCredential,
    ) -> Result<reqwest::RequestBuilder, UpstreamError> {
        let managed = ["authorization", "x-opencode-session", "user-agent"];
        let mut map = pass_through_headers(headers, &managed)?;
        map.insert(AUTHORIZATION, bearer_value(credential)?);
        if let Some(session) = session_id {
            let value =
                HeaderValue::from_str(session).map_err(|_| UpstreamError::MalformedResponse)?;
            map.insert("x-opencode-session", value);
        }
        finish_headers(&mut map, user_agent)?;
        Ok(builder.headers(map))
    }

    async fn get_bytes(
        &self,
        path: &str,
        credential: &UpstreamCredential,
    ) -> Result<Vec<u8>, UpstreamError> {
        let builder = self
            .http
            .get(self.endpoint(path))
            .timeout(METER_ENDPOINT_TIMEOUT);
        let builder =
            Self::apply_headers(builder, &[], None, self.config.user_agent(), credential)?;
        let mut response = send(builder).await?;
        let status = response.status().as_u16();
        if !(200..=299).contains(&status) {
            let body = read_bounded_body(&mut response).await;
            return Err(
                classify_error_status(status, &body).unwrap_or(UpstreamError::MalformedResponse)
            );
        }
        let bytes = read_bounded_meter_body(&mut response).await?;
        Ok(bytes)
    }
}

impl UpstreamClient for OpenCodeGoClient {
    type Exchange = OpenCodeGoExchange;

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
        let builder = Self::apply_headers(
            builder,
            request.headers(),
            Some(request.session_id()),
            &agent,
            credential,
        )?;
        let mut response = send(builder).await?;
        let status = response.status().as_u16();
        // Failover-relevant statuses become errors before the first byte so
        // the key pool never streams bytes from two keys (docs/specs/core/02-key-pool.md).
        if matches!(status, 401 | 403 | 429 | 500..=599) {
            let body = read_bounded_body(&mut response).await;
            if let Some(error) = classify_error_status(status, &body) {
                return Err(error);
            }
        }
        let head = response_head(&response);
        Ok((head, OpenCodeGoExchange::new(response)))
    }

    async fn model_catalog(
        &self,
        credential: &UpstreamCredential,
    ) -> Result<ModelCatalog, UpstreamError> {
        let bytes = self.get_bytes("/v1/models", credential).await?;
        catalog_from_json(bytes)
    }

    fn priced_models(
        &self,
        _credential: &UpstreamCredential,
        catalog_bytes: &[u8],
    ) -> Vec<ocp_upstream_contract::PricedModel> {
        catalog::parse_priced_models(catalog_bytes)
    }

    async fn usage(&self, credential: &UpstreamCredential) -> Result<UpstreamUsage, UpstreamError> {
        let bytes = self.get_bytes("/v1/usage", credential).await?;
        usage::parse_usage_body(&bytes).map_err(|()| UpstreamError::MalformedResponse)
    }

    async fn free_models(
        &self,
        credential: &UpstreamCredential,
    ) -> Result<HashSet<String>, UpstreamError> {
        let catalog = self.model_catalog(credential).await?;
        catalog::parse_free_models(catalog.as_bytes())
    }
}

#[cfg(test)]
mod meter_tests;
#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_helpers;
#[cfg(test)]
mod unit_tests;
#[cfg(test)]
mod usage_ext_tests;

pub mod config_schema;
