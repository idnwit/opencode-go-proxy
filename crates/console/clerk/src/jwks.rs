//! Clerk JWKS fetch and cache.
//!
//! `docs/specs/console/01-identity.md` verification rule 1: verify RS256
//! signatures against JWKS from `<fapi>/.well-known/jwks.json`; cache keys
//! and refetch on unknown `kid`.

use parking_lot::RwLock;
use std::time::{Duration, Instant};

use serde::Deserialize;

/// Minimum cache lifetime before a refetch is attempted even under
/// unknown-kid pressure, bounding churn when tokens present bogus key ids.
const REFRESH_COOLDOWN: Duration = Duration::from_secs(30);

/// Minimum delay after a failed fetch before the next attempt, so a Clerk
/// outage costs one fetch per window instead of one per console request.
/// A successful fetch clears it, so healthy key rotation is never delayed.
const FAILURE_COOLDOWN: Duration = Duration::from_secs(5);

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
    failed_at: Option<Instant>,
}

impl CacheState {
    /// Returns whether both the failure and the success cooldown allow a
    /// fetch at `now`.
    fn fetch_due(&self, now: Instant) -> bool {
        let elapsed = |since: Option<Instant>, cooldown| {
            since.is_none_or(|instant| now.saturating_duration_since(instant) >= cooldown)
        };
        elapsed(self.failed_at, FAILURE_COOLDOWN) && elapsed(self.fetched_at, REFRESH_COOLDOWN)
    }
}

/// A caching JWKS key source for one Clerk frontend API origin.
pub(crate) struct JwksCache {
    frontend_api: String,
    http: reqwest::Client,
    state: RwLock<CacheState>,
}

impl JwksCache {
    /// Creates an empty cache; the first lookup fetches over the network.
    pub(crate) fn new(frontend_api: String, http: reqwest::Client) -> Self {
        Self {
            frontend_api,
            http,
            state: RwLock::new(CacheState {
                keys: Vec::new(),
                fetched_at: None,
                failed_at: None,
            }),
        }
    }

    /// Returns the JWKS document URL for this frontend API.
    pub(crate) fn document_url(&self) -> String {
        format!("{}/.well-known/jwks.json", self.frontend_api)
    }

    /// Looks up one key by id, fetching or refetching as needed.
    ///
    /// Refetch-on-unknown-kid implements key rotation without restart.
    pub(crate) async fn key_for(&self, kid: &str) -> Option<Jwk> {
        if let Some(key) = self.lookup(kid) {
            return Some(key);
        }
        if self.should_refetch() {
            self.refetch().await.ok()?;
            return self.lookup(kid);
        }
        None
    }

    /// Returns whether the cooldowns since the last successful and the last
    /// failed fetch have both elapsed.
    fn should_refetch(&self) -> bool {
        self.state.read().fetch_due(Instant::now())
    }

    fn lookup(&self, kid: &str) -> Option<Jwk> {
        self.state
            .read()
            .keys
            .iter()
            .find(|key| key.kid == kid)
            .cloned()
    }

    /// Fetches the JWKS document and replaces the cached key set; a failure
    /// keeps the cached keys and starts the failure cooldown.
    pub(crate) async fn refetch(&self) -> Result<(), JwksError> {
        let fetched = self.fetch_keys().await;
        let mut state = self.state.write();
        match fetched {
            Ok(keys) => {
                state.keys = keys;
                state.fetched_at = Some(Instant::now());
                state.failed_at = None;
                Ok(())
            }
            Err(error) => {
                state.failed_at = Some(Instant::now());
                Err(error)
            }
        }
    }

    async fn fetch_keys(&self) -> Result<Vec<Jwk>, JwksError> {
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
        Ok(valid)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn cooldowns_bound_fetches_without_delaying_healthy_rotation() {
        let start = Instant::now();
        let state = |fetched_at, failed_at| CacheState {
            keys: Vec::new(),
            fetched_at,
            failed_at,
        };
        let secs = |value| start + Duration::from_secs(value);
        let cases = [
            ("never fetched", state(None, None), 0, true),
            ("just failed", state(None, Some(start)), 4, false),
            ("failure cooled down", state(None, Some(start)), 5, true),
            ("fresh keys", state(Some(start), None), 29, false),
            ("healthy rotation", state(Some(start), None), 30, true),
            (
                "rotation failed",
                state(Some(start), Some(secs(40))),
                41,
                false,
            ),
            (
                "rotation retried",
                state(Some(start), Some(secs(40))),
                45,
                true,
            ),
        ];
        for (case, state, at, want) in cases {
            assert_eq!(state.fetch_due(secs(at)), want, "case={case}");
        }
    }

    #[tokio::test]
    async fn outage_does_not_fetch_once_per_lookup() {
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        let app = axum::Router::new().route(
            "/.well-known/jwks.json",
            axum::routing::get(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                async { axum::http::StatusCode::SERVICE_UNAVAILABLE }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let base = format!("http://{}", listener.local_addr().expect("local addr"));
        tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
        let cache = JwksCache::new(base, reqwest::Client::new());
        for _ in 0..3 {
            assert!(cache.key_for("kid-1").await.is_none(), "case=fails closed");
        }
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "case=one fetch per cooldown"
        );
    }
}
