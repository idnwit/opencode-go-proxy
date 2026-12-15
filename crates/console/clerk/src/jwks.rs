//! Clerk JWKS fetch and cache.
//!
//! `docs/specs/console/01-identity.md` verification rule 1: verify RS256
//! signatures against JWKS from `<fapi>/.well-known/jwks.json`; cache keys
//! and refetch on unknown `kid`.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;

/// Minimum cache lifetime before a refetch is attempted even under
/// unknown-kid pressure, bounding churn when tokens present bogus key ids.
const REFRESH_COOLDOWN: Duration = Duration::from_secs(30);

/// One parsed JWK RSA key entry.
#[derive(Clone, Deserialize)]
pub struct Jwk {
    /// Key id.
    pub kid: String,
    /// Base64url-encoded RSA modulus.
    pub n: String,
    /// Base64url-encoded RSA exponent.
    pub e: String,
}

#[derive(Deserialize)]
struct JwksDocument {
    keys: Vec<Jwk>,
}

struct CacheState {
    keys: Vec<Jwk>,
    fetched_at: Option<Instant>,
}

/// A caching JWKS key source for one Clerk frontend API origin.
pub struct JwksCache {
    frontend_api: String,
    http: reqwest::Client,
    state: Mutex<CacheState>,
}

impl JwksCache {
    /// Creates an empty cache; the first lookup fetches over the network.
    pub fn new(frontend_api: String, http: reqwest::Client) -> Self {
        Self {
            frontend_api,
            http,
            state: Mutex::new(CacheState {
                keys: Vec::new(),
                fetched_at: None,
            }),
        }
    }

    /// Returns the JWKS document URL for this frontend API.
    pub fn document_url(&self) -> String {
        format!("{}/.well-known/jwks.json", self.frontend_api)
    }

    /// Looks up one key by id, fetching or refetching as needed.
    ///
    /// Refetch-on-unknown-kid implements key rotation without restart. A
    /// poisoned lock fails closed to `None`: verification then fails rather
    /// than trusting stale or partial key material.
    pub async fn key_for(&self, kid: &str) -> Option<Jwk> {
        if let Some(key) = self.lookup(kid) {
            return Some(key);
        }
        if self.should_refetch() {
            self.refetch().await.ok()?;
            return self.lookup(kid);
        }
        None
    }

    /// Returns whether the cache holds no keys or the cooldown elapsed since
    /// the last successful fetch.
    fn should_refetch(&self) -> bool {
        let Ok(state) = self.state.lock() else {
            return true;
        };
        match state.fetched_at {
            None => true,
            Some(instant) => instant.elapsed() >= REFRESH_COOLDOWN,
        }
    }

    fn lookup(&self, kid: &str) -> Option<Jwk> {
        let state = self.state.lock().ok()?;
        state.keys.iter().find(|key| key.kid == kid).cloned()
    }

    /// Fetches the JWKS document and replaces the cached key set.
    pub async fn refetch(&self) -> Result<(), JwksError> {
        let response = self
            .http
            .get(self.document_url())
            .send()
            .await
            .map_err(|_| JwksError::FetchFailed)?;
        if !response.status().is_success() {
            return Err(JwksError::FetchFailed);
        }
        let document: JwksDocument = response.json().await.map_err(|_| JwksError::Malformed)?;
        let valid: Vec<Jwk> = document
            .keys
            .into_iter()
            .filter(|key| !key.kid.is_empty() && !key.n.is_empty() && !key.e.is_empty())
            .collect();
        if valid.is_empty() {
            return Err(JwksError::Malformed);
        }
        let mut state = self.state.lock().map_err(|_| JwksError::FetchFailed)?;
        state.keys = valid;
        state.fetched_at = Some(Instant::now());
        Ok(())
    }
}

/// JWKS fetch and parse failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JwksError {
    /// The document could not be fetched.
    FetchFailed,
    /// The document was malformed or empty.
    Malformed,
}

impl JwksError {
    /// Returns the stable error code used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::FetchFailed => "jwks_fetch_failed",
            Self::Malformed => "malformed_jwks",
        }
    }
}
