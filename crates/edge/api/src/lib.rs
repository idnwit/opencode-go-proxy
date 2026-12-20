#![doc = include_str!("../README.md")]

pub mod hop;

use std::fmt;
use std::future::Future;

use ocp_pipeline_core::ProtocolFamily;
use serde::Serialize;

/// A downstream bearer key carried only while authenticating one request.
pub struct DownstreamCredential {
    value: String,
}

impl DownstreamCredential {
    /// Creates a redacting downstream credential wrapper.
    pub fn new(value: String) -> Self {
        Self { value }
    }

    /// Returns the credential for hash-based authentication.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for DownstreamCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DownstreamCredential(<redacted>)")
    }
}

/// One downstream header after hop-by-hop removal.
pub struct DownstreamHeader {
    name: String,
    value: String,
}

impl DownstreamHeader {
    /// Creates one downstream header.
    pub fn new(name: String, value: String) -> Self {
        Self { name, value }
    }

    /// Returns the header name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Returns the header value.
    pub fn value(&self) -> &str {
        &self.value
    }
}

fn is_control(byte: u8) -> bool {
    byte < 0x20 || byte == 0x7F
}

/// RFC 7230 token characters are the only valid header-name bytes; anything
/// else — control bytes, separators, whitespace — never round-trips into a
/// synthesized request head safely.
fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// RFC 7230 field-values allow visible ASCII, whitespace, and obs-text;
/// control bytes other than horizontal tab are rejected.
fn valid_header_value(value: &str) -> bool {
    value.bytes().all(|b| b == 0x09 || !is_control(b))
}

/// A pass-through inference request as observed at the downstream boundary.
pub struct InferenceRequest {
    protocol: ProtocolFamily,
    path: String,
    headers: Vec<DownstreamHeader>,
    body: Vec<u8>,
    credential: DownstreamCredential,
    session_id: Option<String>,
    routed_model: Option<String>,
}

impl InferenceRequest {
    /// Creates a validated downstream inference request.
    pub fn new(
        protocol: ProtocolFamily,
        path: String,
        headers: Vec<DownstreamHeader>,
        body: Vec<u8>,
        credential: DownstreamCredential,
        session_id: Option<String>,
    ) -> Result<Self, ProxyError> {
        if !path.starts_with('/') {
            return Err(ProxyError::new(
                ErrorCode::ValidationError,
                "inference path must be absolute",
            ));
        }
        // Network input is untrusted: header bytes are later concatenated
        // into an HTTP/1-style request head, so control characters are a
        // CRLF injection vector. Reject them at construction.
        if path.bytes().any(is_control) {
            return Err(ProxyError::new(
                ErrorCode::ValidationError,
                "inference path carries control characters",
            ));
        }
        for header in &headers {
            if !valid_header_name(header.name()) || !valid_header_value(header.value()) {
                return Err(ProxyError::new(
                    ErrorCode::ValidationError,
                    "header bytes carry control characters",
                ));
            }
        }
        Ok(Self {
            protocol,
            path,
            headers,
            body,
            credential,
            session_id,
            routed_model: None,
        })
    }

    pub fn with_routed_model(mut self, model: String) -> Self {
        self.routed_model = Some(model);
        self
    }

    pub fn routed_model(&self) -> Option<&str> {
        self.routed_model.as_deref()
    }

    /// Replaces the body through one transformation, keeping every other
    /// validated field. Used by the provider router for the sanctioned
    /// model-prefix strip of `docs/specs/core/08-provider-routing.md`; the
    /// body carries no validation invariants of its own, so the transform
    /// never re-validates.
    pub fn map_body(mut self, transform: impl FnOnce(&[u8]) -> Vec<u8>) -> Self {
        self.body = transform(&self.body);
        self
    }

    /// Returns the protocol family.
    pub fn protocol(&self) -> ProtocolFamily {
        self.protocol
    }
    /// Returns the downstream path.
    pub fn path(&self) -> &str {
        &self.path
    }
    /// Returns pass-through headers.
    pub fn headers(&self) -> &[DownstreamHeader] {
        &self.headers
    }
    /// Returns the exact body bytes.
    pub fn body(&self) -> &[u8] {
        &self.body
    }
    /// Returns the downstream credential.
    pub fn credential(&self) -> &DownstreamCredential {
        &self.credential
    }
    /// Returns the client session id when supplied.
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }
}

/// Response metadata available before streaming body chunks.
pub struct InferenceResponseHead {
    status: u16,
    headers: Vec<DownstreamHeader>,
}

impl InferenceResponseHead {
    /// Creates response metadata.
    pub fn new(status: u16, headers: Vec<DownstreamHeader>) -> Self {
        Self { status, headers }
    }

    /// Returns the downstream status.
    pub fn status(&self) -> u16 {
        self.status
    }
    /// Returns downstream response headers.
    pub fn headers(&self) -> &[DownstreamHeader] {
        &self.headers
    }
}

/// One live downstream response stream.
pub trait InferenceExchange {
    /// Returns response metadata once upstream headers are known.
    fn head(&self) -> &InferenceResponseHead;

    /// Reads the next downstream body chunk in order.
    fn next_chunk(&mut self) -> impl Future<Output = Result<Option<Vec<u8>>, ProxyError>> + Send;

    /// Cancels downstream and upstream work for this exchange.
    fn cancel(self) -> impl Future<Output = Result<(), ProxyError>> + Send;
}

/// Inference request lifecycle port implemented by the forwarding service.
pub trait InferenceHandler {
    /// The live exchange implementation returned by this handler.
    type Exchange: InferenceExchange;

    fn catalog(
        &self,
        credential: &str,
    ) -> impl Future<Output = Result<Vec<u8>, ProxyError>> + Send {
        let _ = credential;
        async { Ok(b"{\"object\":\"list\",\"data\":[]}".to_vec()) }
    }

    /// Opens one authenticated, quota-checked forwarding exchange.
    fn open(
        &self,
        request: InferenceRequest,
    ) -> impl Future<Output = Result<Self::Exchange, ProxyError>> + Send;
}

/// Stable proxy-generated error codes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum ErrorCode {
    /// Missing or unknown downstream credential.
    UnauthenticatedError,
    /// No upstream key is eligible after failover.
    PoolExhaustedError,
    /// Every upstream attempt failed before a response.
    UpstreamUnreachableError,
    /// Member quota is exhausted at request start.
    QuotaExceededError,
    /// The console service could not validate the caller in time.
    ConsoleServiceUnreachableError,
    /// Boundary validation failed.
    ValidationError,
}

/// A secret-free proxy error.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProxyError {
    code: ErrorCode,
    message: String,
}

impl ProxyError {
    /// Creates a proxy-generated error.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Returns the stable error code.
    pub fn code(&self) -> ErrorCode {
        self.code
    }

    /// Returns the client-safe message.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ProxyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The message is client-safe by construction; secrets never enter it.
        write!(f, "{}: {}", error_kind_name(self.code), self.message)
    }
}

impl std::error::Error for ProxyError {}

/// The upstream-shaped error envelope returned for proxy-generated failures.
#[derive(Serialize)]
pub struct ErrorEnvelope {
    #[serde(rename = "type")]
    kind: &'static str,
    error: ErrorBody,
}

impl ErrorEnvelope {
    /// Builds the upstream-compatible envelope for one proxy error.
    pub fn from_error(error: &ProxyError) -> Self {
        Self {
            kind: "error",
            error: ErrorBody::from_error(error),
        }
    }
}

/// The stable wire type string of one proxy error code.
fn error_kind_name(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::UnauthenticatedError => "UnauthenticatedError",
        ErrorCode::PoolExhaustedError => "PoolExhaustedError",
        ErrorCode::UpstreamUnreachableError => "UpstreamUnreachableError",
        ErrorCode::QuotaExceededError => "QuotaExceededError",
        ErrorCode::ConsoleServiceUnreachableError => "ConsoleServiceUnreachableError",
        ErrorCode::ValidationError => "ValidationError",
    }
}

/// Nested upstream-shaped error body.
#[derive(Serialize)]
pub(crate) struct ErrorBody {
    #[serde(rename = "type")]
    kind: String,
    message: String,
}

impl ErrorBody {
    /// Builds one error body from a proxy error.
    pub(crate) fn from_error(error: &ProxyError) -> Self {
        Self {
            kind: error_kind_name(error.code()).to_owned(),
            message: error.message().to_owned(),
        }
    }
}

#[cfg(test)]
mod tests;
