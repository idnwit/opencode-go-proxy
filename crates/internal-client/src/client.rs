//! The HTTP client core: base URL, bearer service token, bounded deadlines.
//!
//! Deadline values implement `docs/specs/core/06-account-service.md`: the
//! validate hot path carries a bounded deadline of 5 seconds (spec rule 1),
//! after which validation counts as unreachable and fails closed. Report and
//! sync are off the response path and share a looser per-attempt deadline.

use ocp_internal_api::{
    PoolSyncRequest, PoolSyncResponse, ServiceToken, UsageReportRequest, UsageReportResponse,
    ValidateRequest, ValidateResponse,
};

use crate::error::ClientError;

/// Bounded deadline of one validate call in seconds; spec rule 1 makes a
/// timeout count as unreachable, and validation fails closed.
pub const VALIDATE_DEADLINE_SECS: u64 = 5;

/// Per-attempt deadline of usage report and pool sync calls in seconds.
pub const OFFPATH_DEADLINE_SECS: u64 = 10;

/// Maximum host length accepted in configuration; guards against
/// degenerate URLs without constraining legitimate deployments.
const MAX_BASE_URL_LEN: usize = 2048;

/// HTTP client for the account service internal API.
///
/// One client serves every endpoint of the service pair; it is cheap to
/// clone because `reqwest::Client` is internally shared.
#[derive(Clone)]
pub struct InternalClient {
    http: reqwest::Client,
    base_url: String,
    token: ServiceToken,
}

impl std::fmt::Debug for InternalClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InternalClient")
            .field("base_url", &self.base_url)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl InternalClient {
    /// Creates a client for one account service base URL and service token.
    ///
    /// `base_url` is the service origin (for example
    /// `http://127.0.0.1:8082`); endpoint paths append below it. TLS or
    /// loopback enforcement is a composition-root configuration concern
    /// (`OCP_ACCOUNT_SERVICE_URL` validation), not repeated here.
    pub fn new(base_url: impl Into<String>, token: ServiceToken) -> Result<Self, ClientError> {
        let base_url = base_url.into();
        if base_url.is_empty() || base_url.len() > MAX_BASE_URL_LEN {
            return Err(ClientError::InvalidConfig);
        }
        let http = reqwest::Client::builder()
            .build()
            .map_err(|_| ClientError::InvalidConfig)?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            token,
        })
    }

    /// Returns the configured base URL.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Returns the shared HTTP client for sibling endpoint surfaces.
    ///
    /// Exposed crate-internally for the console endpoint client; the token
    /// is secret and never leaves this crate except into outbound wire auth.
    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// Returns the raw service token for wire authentication headers.
    pub(crate) fn token_expose(&self) -> &str {
        self.token.expose()
    }

    /// `POST /internal/auth/validate` with the hot-path bounded deadline.
    pub async fn validate(
        &self,
        request: &ValidateRequest,
    ) -> Result<ValidateResponse, ClientError> {
        self.post("/internal/auth/validate", request, VALIDATE_DEADLINE_SECS)
            .await
    }

    /// `POST /internal/usage/report`; one attempt of the retry loop.
    pub async fn report(
        &self,
        request: &UsageReportRequest,
    ) -> Result<UsageReportResponse, ClientError> {
        self.post("/internal/usage/report", request, OFFPATH_DEADLINE_SECS)
            .await
    }

    /// `POST /internal/pool/sync`: runtime status up, authoritative set down.
    pub async fn pool_sync(
        &self,
        request: &PoolSyncRequest,
    ) -> Result<PoolSyncResponse, ClientError> {
        self.post("/internal/pool/sync", request, OFFPATH_DEADLINE_SECS)
            .await
    }

    /// Posts one JSON body to one internal endpoint with a bounded deadline.
    ///
    /// Transport failure, timeout, non-success status, and malformed bodies
    /// each map to their own stable error kind; the service token never
    /// appears in any error.
    async fn post<Req, Res>(
        &self,
        path: &str,
        body: &Req,
        deadline_secs: u64,
    ) -> Result<Res, ClientError>
    where
        Req: serde::Serialize + Sync,
        Res: serde::de::DeserializeOwned,
    {
        let url = format!("{}{}", self.base_url, path);
        enum PostFailure {
            Transport,
            UnexpectedStatus,
            Malformed,
        }
        let deadline = std::time::Duration::from_secs(deadline_secs);
        let work = async {
            let response = self
                .http
                .post(&url)
                .bearer_auth(self.token.expose())
                .json(body)
                .send()
                .await
                .map_err(|error| {
                    tracing::warn!(
                        code = ClientError::Unreachable.code(),
                        "internal api call failed: {error}"
                    );
                    PostFailure::Transport
                })?;
            if !response.status().is_success() {
                tracing::warn!(
                    code = ClientError::UnexpectedStatus.code(),
                    status = response.status().as_u16(),
                    "internal api answered non-success"
                );
                return Err(PostFailure::UnexpectedStatus);
            }
            response.json::<Res>().await.map_err(|_| {
                tracing::warn!(
                    code = ClientError::MalformedResponse.code(),
                    "internal api response did not match the wire contract"
                );
                PostFailure::Malformed
            })
        };
        // One deadline covers connect, send, status headers, and the response
        // body. Splitting the timeout at `send()` would let a peer hold the
        // validate hot path open indefinitely after promising a body.
        match tokio::time::timeout(deadline, work).await {
            Ok(Ok(parsed)) => Ok(parsed),
            Ok(Err(PostFailure::Transport)) | Err(_) => {
                tracing::warn!(
                    code = ClientError::Unreachable.code(),
                    deadline_secs,
                    "internal api call timed out or failed"
                );
                Err(ClientError::Unreachable)
            }
            Ok(Err(PostFailure::UnexpectedStatus)) => Err(ClientError::UnexpectedStatus),
            Ok(Err(PostFailure::Malformed)) => Err(ClientError::MalformedResponse),
        }
    }
}
