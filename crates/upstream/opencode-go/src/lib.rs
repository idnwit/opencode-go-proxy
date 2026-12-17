#![doc = include_str!("../README.md")]

mod catalog;
mod error;
mod exchange;
mod time;
mod usage;
mod wire;

use std::collections::HashSet;
use std::time::Duration;

use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamHeader,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue, USER_AGENT};

pub use exchange::OpenCodeGoExchange;

use crate::error::{classify_error_status, classify_transport_error};

/// Connect timeout for upstream TCP/TLS setup. No provider spec value exists;
/// network-class failures feed the 60-second key cooldown of
/// docs/specs/core/02-key-pool.md, so this stays short.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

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
    /// The base URL must be an HTTPS URL: the provider serves
    /// `https://opencode.ai` (docs/specs/providers/01-opencode-go.md) and
    /// upstream credentials must never travel in cleartext.
    ///
    /// Plain HTTP is accepted only when the host is exactly a loopback IP
    /// literal (`127.0.0.0/8` or `::1`) so in-process fake upstreams and local
    /// development rigs can run without TLS. This exception is intentionally
    /// narrow: host *names* — including `localhost`, whose resolution is
    /// environment-dependent — do not qualify, and neither do userinfo,
    /// query, or fragment components, which never belong in a service base
    /// URL. `TBD: an explicit operator opt-in flag for cleartext loopback in
    /// the application config layer`.
    pub fn new(base_url: String, user_agent: String) -> Result<Self, OpenCodeGoConfigError> {
        let Ok(url) = reqwest::Url::parse(&base_url) else {
            return Err(OpenCodeGoConfigError::InvalidBaseUrl);
        };
        // `host_str` keeps the square brackets of IPv6 literals, which
        // `IpAddr` parsing does not; strip them before the literal check.
        let exact_loopback = url
            .host_str()
            .map(|h| h.trim_start_matches('[').trim_end_matches(']'))
            .and_then(|h| h.parse::<std::net::IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
        let host_ok = match url.scheme() {
            "https" => true,
            "http" => exact_loopback,
            _ => false,
        };
        let surprises = !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some();
        if !host_ok || url.host_str().is_none() || surprises {
            return Err(OpenCodeGoConfigError::InvalidBaseUrl);
        }
        if user_agent.is_empty()
            || !user_agent
                .bytes()
                .all(|b| (0x20..=0x7e).contains(&b) || b >= 0x80)
        {
            return Err(OpenCodeGoConfigError::InvalidUserAgent);
        }
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_string(),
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
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .use_rustls_tls()
            .build()
            .map_err(|_| OpenCodeGoConfigError::TransportInit)?;
        Ok(Self { config, http })
    }

    /// Returns client configuration.
    pub fn config(&self) -> &OpenCodeGoConfig {
        &self.config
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
        let mut map = HeaderMap::new();
        for header in headers {
            if managed.contains(&header.name().to_ascii_lowercase().as_str()) {
                continue;
            }
            let name = HeaderName::try_from(header.name())
                .map_err(|_| UpstreamError::MalformedResponse)?;
            let value = HeaderValue::from_str(header.value())
                .map_err(|_| UpstreamError::MalformedResponse)?;
            map.append(name, value);
        }
        let bearer = format!("Bearer {}", credential.expose());
        let auth = HeaderValue::from_str(&bearer).map_err(|_| UpstreamError::InvalidCredential)?;
        map.insert(AUTHORIZATION, auth);
        if let Some(session) = session_id {
            let value =
                HeaderValue::from_str(session).map_err(|_| UpstreamError::MalformedResponse)?;
            map.insert("x-opencode-session", value);
        }
        let agent =
            HeaderValue::from_str(user_agent).map_err(|_| UpstreamError::MalformedResponse)?;
        map.insert(USER_AGENT, agent);
        Ok(builder.headers(map))
    }

    fn chained_user_agent(&self, request: &UpstreamRequest) -> String {
        if request.user_agent().is_empty() {
            self.config.user_agent().to_string()
        } else {
            format!("{} {}", self.config.user_agent(), request.user_agent())
        }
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
        let mut response = builder
            .send()
            .await
            .map_err(|e| classify_transport_error(&e))?;
        let status = response.status().as_u16();
        if !(200..=299).contains(&status) {
            let body = wire::read_bounded_body(&mut response).await;
            return Err(
                classify_error_status(status, &body).unwrap_or(UpstreamError::MalformedResponse)
            );
        }
        let bytes = wire::read_bounded_meter_body(&mut response).await?;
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
        let agent = self.chained_user_agent(&request);
        let builder = Self::apply_headers(
            builder,
            request.headers(),
            Some(request.session_id()),
            &agent,
            credential,
        )?;
        let mut response = builder
            .send()
            .await
            .map_err(|e| classify_transport_error(&e))?;
        let status = response.status().as_u16();
        // Failover-relevant statuses become errors before the first byte so
        // the key pool never streams bytes from two keys (docs/specs/core/02-key-pool.md).
        if matches!(status, 401 | 403 | 429 | 500..=599) {
            let body = wire::read_bounded_body(&mut response).await;
            if let Some(error) = classify_error_status(status, &body) {
                return Err(error);
            }
        }
        let head = wire::response_head(&response);
        Ok((head, OpenCodeGoExchange::new(response)))
    }

    async fn model_catalog(
        &self,
        credential: &UpstreamCredential,
    ) -> Result<ModelCatalog, UpstreamError> {
        let bytes = self.get_bytes("/v1/models", credential).await?;
        // The catalog is a byte-identical pass-through, but the boundary still
        // validates that the payload is JSON at all before caching it.
        if serde_json::from_slice::<serde_json::Value>(&bytes).is_err() {
            return Err(UpstreamError::MalformedResponse);
        }
        Ok(ModelCatalog::from_bytes(bytes))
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
