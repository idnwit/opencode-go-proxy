//! RS256 session-token verification against cached Clerk JWKS.

use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;

use ocp_console_usecases::ConsoleIdentity;

use crate::{ClerkConfig, JwksCache};

/// Clerk session claims used by the console.
///
/// Required per `docs/specs/console/01-identity.md` rule 3: `sub` (user id)
/// and `sid` (session id). Email and organization role feed role resolution;
/// both are optional because claim shapes vary with Clerk configuration.
#[derive(Clone, Debug, Deserialize)]
pub struct Claims {
    /// Clerk user id.
    pub sub: String,
    /// Clerk session id.
    pub sid: String,
    /// Expiry in unix seconds.
    pub exp: Option<u64>,
    /// Not-before in unix seconds.
    pub nbf: Option<u64>,
    /// Issuer: the Clerk frontend API origin.
    pub iss: Option<String>,
    /// Primary email when surfaced by the session token template.
    pub email: Option<String>,
    /// Organization role claim `o.rol` surfaced as a flattened field.
    #[serde(rename = "org_role")]
    pub org_role: Option<String>,
}

/// The detailed verification outcome for handshake decisions.
pub enum VerifyOutcome {
    /// Signature and claims verified; carries console identity.
    Valid(ConsoleIdentity),
    /// The token is signed correctly but outside its validity window.
    Expired,
    /// The token fails signature, shape, or required-claim validation.
    Invalid,
}

/// Verifies one session JWT against cached Clerk JWKS.
///
/// Leeway of [`crate::CLOCK_LEEWAY_SECS`] applies to `nbf` and `exp` per
/// `docs/specs/console/01-identity.md` rule 2. Unknown key ids trigger a
/// cache refetch inside [`JwksCache::key_for`], implementing key rotation.
pub(crate) async fn verify_token(
    cache: &JwksCache,
    token: &str,
    config: &ClerkConfig,
) -> Result<VerifyOutcome, ocp_console_usecases::ConsoleError> {
    let header = match jsonwebtoken::decode_header(token) {
        Ok(header) => header,
        Err(_) => return Ok(VerifyOutcome::Invalid),
    };
    if header.alg != Algorithm::RS256 {
        return Ok(VerifyOutcome::Invalid);
    }
    let Some(kid) = header.kid else {
        return Ok(VerifyOutcome::Invalid);
    };
    let Some(jwk) = cache.key_for(&kid).await else {
        return Ok(VerifyOutcome::Invalid);
    };
    let Ok(key) = DecodingKey::from_rsa_components(&jwk.n, &jwk.e) else {
        return Ok(VerifyOutcome::Invalid);
    };
    let mut validation = Validation::new(Algorithm::RS256);
    validation.leeway = crate::CLOCK_LEEWAY_SECS;
    validation.validate_exp = true;
    validation.validate_nbf = true;
    validation.required_spec_claims = std::collections::HashSet::new();
    let result = jsonwebtoken::decode::<Claims>(token, &key, &validation);
    match result {
        Ok(data) => {
            let claims = data.claims;
            if !required_claims_valid(&claims, config) {
                return Ok(VerifyOutcome::Invalid);
            }
            let Some(identity) =
                crate::identity_from_claims(&claims, config.bootstrap_admin_emails())
            else {
                return Ok(VerifyOutcome::Invalid);
            };
            Ok(VerifyOutcome::Valid(identity))
        }
        Err(error) => {
            use jsonwebtoken::errors::ErrorKind;
            if matches!(
                error.kind(),
                ErrorKind::ExpiredSignature | ErrorKind::ImmatureSignature
            ) {
                Ok(VerifyOutcome::Expired)
            } else {
                Ok(VerifyOutcome::Invalid)
            }
        }
    }
}

/// `docs/specs/console/01-identity.md` verification rule 3: required claims
/// are `sub`, `sid`, and `exp` — a token without expiry is invalid. The
/// `iss` claim must match the configured frontend API origin exactly after
/// trailing-slash normalization; Clerk issues `iss` as the frontend API
/// origin.
fn required_claims_valid(claims: &Claims, config: &ClerkConfig) -> bool {
    if claims.sub.is_empty() || claims.sid.is_empty() || claims.exp.is_none() {
        return false;
    }
    claims
        .iss
        .as_deref()
        .is_some_and(|iss| iss.trim_end_matches('/') == config.frontend_api())
}
