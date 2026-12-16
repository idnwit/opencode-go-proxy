#![doc = include_str!("../README.md")]

pub mod hop;

use std::fmt;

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
        })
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
#[allow(
    async_fn_in_trait,
    reason = "native async port traits are intentional workspace contracts"
)]
pub trait InferenceExchange {
    /// Returns response metadata once upstream headers are known.
    fn head(&self) -> &InferenceResponseHead;

    /// Reads the next downstream body chunk in order.
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ProxyError>;

    /// Cancels downstream and upstream work for this exchange.
    async fn cancel(self) -> Result<(), ProxyError>;
}

/// Inference request lifecycle port implemented by the forwarding service.
#[allow(
    async_fn_in_trait,
    reason = "native async port traits are intentional workspace contracts"
)]
pub trait InferenceHandler {
    /// The live exchange implementation returned by this handler.
    type Exchange: InferenceExchange;

    /// Opens one authenticated, quota-checked forwarding exchange.
    async fn open(&self, request: InferenceRequest) -> Result<Self::Exchange, ProxyError>;
}

/// HTTP methods meaningful to the machine admin surface
/// (`docs/specs/core/05-admin-api.md`); any other method maps to `Other` at
/// the transport and is rejected with 405 by routing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdminMethod {
    /// Read-only retrieval.
    Get,
    /// Creation and action endpoints.
    Post,
    /// Set, replace, or clear endpoints.
    Put,
    /// Revocation and removal endpoints.
    Delete,
    /// Any method outside the admin surface vocabulary.
    Other,
}

/// A non-streaming machine admin request.
pub struct AdminRequest {
    method: AdminMethod,
    path: String,
    headers: Vec<DownstreamHeader>,
    body: Vec<u8>,
}

impl AdminRequest {
    /// Creates an admin request after extracting the admin bearer credential into headers.
    pub fn new(
        method: AdminMethod,
        path: String,
        headers: Vec<DownstreamHeader>,
        body: Vec<u8>,
    ) -> Self {
        Self {
            method,
            path,
            headers,
            body,
        }
    }

    /// Returns the request method.
    pub fn method(&self) -> AdminMethod {
        self.method
    }

    /// Returns the admin path inside `/admin/`.
    pub fn path(&self) -> &str {
        &self.path
    }
    /// Returns request headers.
    pub fn headers(&self) -> &[DownstreamHeader] {
        &self.headers
    }
    /// Returns exact body bytes.
    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

/// A non-streaming machine admin response.
pub struct AdminResponse {
    status: u16,
    headers: Vec<DownstreamHeader>,
    body: Vec<u8>,
}

impl AdminResponse {
    /// Creates an admin response.
    pub fn new(status: u16, headers: Vec<DownstreamHeader>, body: Vec<u8>) -> Self {
        Self {
            status,
            headers,
            body,
        }
    }

    /// Returns the status code.
    pub fn status(&self) -> u16 {
        self.status
    }
    /// Returns response headers.
    pub fn headers(&self) -> &[DownstreamHeader] {
        &self.headers
    }
    /// Returns exact body bytes.
    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

/// Machine admin lifecycle port implemented by the admin service.
#[allow(
    async_fn_in_trait,
    reason = "native async port traits are intentional workspace contracts"
)]
pub trait AdminHandler {
    /// Handles one authenticated machine admin request.
    async fn handle(&self, request: AdminRequest) -> Result<AdminResponse, ProxyError>;
}

/// Stable proxy-generated error codes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum ErrorCode {
    /// Missing or unknown downstream or admin credential.
    UnauthenticatedError,
    /// No upstream key is eligible after failover.
    PoolExhaustedError,
    /// Every upstream attempt failed before a response.
    UpstreamUnreachableError,
    /// Member quota is exhausted at request start.
    QuotaExceededError,
    /// The account service could not validate the caller in time.
    AccountServiceUnreachableError,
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

    /// Returns the nested error body.
    pub fn error(&self) -> &ErrorBody {
        &self.error
    }
}

/// The stable wire type string of one proxy error code.
fn error_kind_name(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::UnauthenticatedError => "UnauthenticatedError",
        ErrorCode::PoolExhaustedError => "PoolExhaustedError",
        ErrorCode::UpstreamUnreachableError => "UpstreamUnreachableError",
        ErrorCode::QuotaExceededError => "QuotaExceededError",
        ErrorCode::AccountServiceUnreachableError => "AccountServiceUnreachableError",
        ErrorCode::ValidationError => "ValidationError",
    }
}

/// Nested upstream-shaped error body.
#[derive(Serialize)]
pub struct ErrorBody {
    #[serde(rename = "type")]
    kind: String,
    message: String,
}

impl ErrorBody {
    /// Builds one error body from a proxy error.
    pub fn from_error(error: &ProxyError) -> Self {
        Self {
            kind: error_kind_name(error.code()).to_owned(),
            message: error.message().to_owned(),
        }
    }

    /// Returns the stable wire type string.
    pub fn kind(&self) -> &str {
        &self.kind
    }
    /// Returns the client-safe message.
    pub fn message(&self) -> &str {
        &self.message
    }
}

#[cfg(test)]
mod tests;
