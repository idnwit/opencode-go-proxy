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
    /// Issuer: the Clerk frontend API origin.
    pub iss: Option<String>,
    /// Primary email when surfaced by the session token template.
    pub email: Option<String>,
    /// Organization role claim `o.rol` surfaced as a flattened field.
    #[serde(rename = "org_role")]
    pub org_role: Option<String>,
}

/// The detailed verification outcome for handshake decisions.
pub(crate) enum VerifyOutcome {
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
    let Some(key) = decoding_key_for(cache, token).await else {
        return Ok(VerifyOutcome::Invalid);
    };
    let mut validation = Validation::new(Algorithm::RS256);
    validation.leeway = crate::CLOCK_LEEWAY_SECS;
    validation.validate_exp = true;
    validation.validate_nbf = true;
    validation.required_spec_claims = std::collections::HashSet::new();
    match jsonwebtoken::decode::<Claims>(token, &key, &validation) {
        Ok(data) => Ok(valid_claims_outcome(data.claims, config)),
        Err(error) => Ok(decode_error_outcome(&error)),
    }
}

/// Resolves the RS256 decoding key for one token's `kid` header claim.
///
/// Unknown key ids trigger a cache refetch inside [`JwksCache::key_for`],
/// implementing key rotation. Any header-shape or key-material failure
/// yields `None`, which the caller treats as an invalid token.
async fn decoding_key_for(cache: &JwksCache, token: &str) -> Option<DecodingKey> {
    let header = jsonwebtoken::decode_header(token).ok()?;
    if header.alg != Algorithm::RS256 {
        return None;
    }
    let jwk = cache.key_for(&header.kid?).await?;
    DecodingKey::from_rsa_components(&jwk.n, &jwk.e).ok()
}

/// Maps verified claims onto the outcome: invalid when required claims or
/// identity resolution fail, valid with the console identity otherwise.
fn valid_claims_outcome(claims: Claims, config: &ClerkConfig) -> VerifyOutcome {
    if !required_claims_valid(&claims, config) {
        return VerifyOutcome::Invalid;
    }
    match crate::identity_from_claims(&claims, config.bootstrap_admin_emails()) {
        Some(identity) => VerifyOutcome::Valid(identity),
        None => VerifyOutcome::Invalid,
    }
}

/// Classifies a decode failure: expiry-window failures are `Expired` so the
/// handshake logic can refresh, everything else is `Invalid`.
fn decode_error_outcome(error: &jsonwebtoken::errors::Error) -> VerifyOutcome {
    use jsonwebtoken::errors::ErrorKind;
    if matches!(
        error.kind(),
        ErrorKind::ExpiredSignature | ErrorKind::ImmatureSignature
    ) {
        VerifyOutcome::Expired
    } else {
        VerifyOutcome::Invalid
    }
}

/// Session-token category tag in Clerk's JOSE header (`cat`).
const JWT_CATEGORY_SESSION_TOKEN: &str = "cl_B7d4PD111AAA";

#[derive(Deserialize)]
struct JwtHeaderCat {
    cat: Option<String>,
}

#[derive(Deserialize)]
struct HandshakeClaims {
    handshake: Vec<String>,
}

/// Verifies a Clerk `__clerk_handshake` RS256 JWT against cached JWKS and
/// returns its sanitized Clerk `Set-Cookie` directives.
pub(crate) async fn verify_handshake_token(
    cache: &JwksCache,
    token: &str,
) -> Result<Vec<String>, ocp_console_usecases::ConsoleError> {
    use ocp_console_usecases::ConsoleError;

    let header = jsonwebtoken::decode_header(token).map_err(|_| ConsoleError::Unauthenticated)?;
    if header.alg != Algorithm::RS256 {
        return Err(ConsoleError::Unauthenticated);
    }
    let Some(kid) = header.kid else {
        return Err(ConsoleError::Unauthenticated);
    };
    if !valid_handshake_header_category(token) {
        return Err(ConsoleError::Unauthenticated);
    }
    let Some(jwk) = cache.key_for(&kid).await else {
        return Err(ConsoleError::Unauthenticated);
    };
    let key = DecodingKey::from_rsa_components(&jwk.n, &jwk.e)
        .map_err(|_| ConsoleError::Unauthenticated)?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.validate_exp = false;
    validation.validate_nbf = false;
    validation.required_spec_claims = std::collections::HashSet::new();
    let data = jsonwebtoken::decode::<HandshakeClaims>(token, &key, &validation)
        .map_err(|_| ConsoleError::Unauthenticated)?;

    Ok(data
        .claims
        .handshake
        .into_iter()
        .filter(|directive| {
            !directive.contains(['\r', '\n']) && is_clerk_cookie_directive(directive)
        })
        .collect())
}

fn valid_handshake_header_category(token: &str) -> bool {
    let Some(encoded_header) = token.split('.').next() else {
        return false;
    };
    let Some(bytes) = decode_base64url(encoded_header) else {
        return false;
    };
    let Ok(parsed) = serde_json::from_slice::<JwtHeaderCat>(&bytes) else {
        return false;
    };
    match parsed.cat {
        None => true,
        Some(cat) => cat == JWT_CATEGORY_SESSION_TOKEN,
    }
}

fn decode_base64url(input: &str) -> Option<Vec<u8>> {
    let mut standard = String::with_capacity(input.len() + 3);
    for ch in input.chars() {
        match ch {
            '-' => standard.push('+'),
            '_' => standard.push('/'),
            other => standard.push(other),
        }
    }
    while !standard.len().is_multiple_of(4) {
        standard.push('=');
    }
    crate::key::decode_base64(&standard)
}

fn is_clerk_cookie_directive(directive: &str) -> bool {
    [
        "__session=",
        "__session_",
        "__client_uat=",
        "__client_uat_",
        "__clerk_db_jwt=",
        "__clerk_db_jwt_",
        "__refresh=",
        "__refresh_",
        "__clerk_handshake=",
    ]
    .iter()
    .any(|prefix| directive.starts_with(prefix))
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
