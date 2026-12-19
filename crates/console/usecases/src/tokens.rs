//! Self-service downstream token operations.
//!
//! `docs/specs/console/03-member-tokens.md`: creation returns plaintext
//! exactly once, revocation is immediate, and members manage only their own
//! tokens.

use std::collections::BTreeMap;

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, PlaintextToken, TokenHash, TokenName, TokenStatus, UserId,
    hash_token,
};
use ocp_storage_contract::{AccountStore, StorageError};

use crate::{ConsoleError, TokenCreation};

/// Maximum active downstream tokens per member.
///
/// `docs/specs/console/03-member-tokens.md` rule 3. Mirrors the admin-service
/// constant; both enforce the same spec bound.
pub const MAX_ACTIVE_TOKENS_PER_MEMBER: usize = 20;

/// Lowercase alphanumeric alphabet for downstream token bodies.
const TOKEN_ALPHABET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// Largest multiple of the alphabet size (36) fitting in a `u8`; random
/// bytes at or above this value are rejected so every alphabet position is
/// equally likely — plain `byte % 36` would favor the first four letters.
const REJECTION_LIMIT: u8 = 252;

/// Builds a downstream token plaintext candidate from injected randomness.
///
/// Shared downstream-token shape rule: `ocp_` plus 32 lowercase
/// alphanumeric characters from `docs/specs/core/03-accounts.md`. Rejection
/// sampling draws further 32-byte blocks from the injected source until 32
/// unbiased characters are collected.
pub(crate) fn token_plaintext(randomness: &(dyn Fn() -> [u8; 32] + Send + Sync)) -> String {
    let mut body = String::with_capacity(32);
    while body.len() < 32 {
        for byte in randomness() {
            if body.len() == 32 {
                break;
            }
            if byte < REJECTION_LIMIT {
                body.push(TOKEN_ALPHABET[usize::from(byte) % 36] as char);
            }
        }
    }
    format!("ocp_{body}")
}

/// Builds an opaque id as `<prefix>` plus lowercase hex.
pub(crate) fn opaque_id(prefix: &str, bytes: &[u8; 32]) -> String {
    let mut id = String::with_capacity(prefix.len() + 64);
    id.push_str(prefix);
    for byte in bytes {
        id.push_str(&format!("{byte:02x}"));
    }
    id
}

/// Derives the list-display mask from a stored token hash.
///
/// NOTE(spec-gap): `docs/specs/console/03-member-tokens.md` shows `ocp_…`
/// plus the last four plaintext characters, but `docs/specs/core/03-accounts.md`
/// rule 2 persists only the SHA-256 hash, so plaintext suffixes are
/// unrecoverable after creation. Until the contract carries a display-hint
/// field, listings mask with the last four hex characters of the hash —
/// stable per token, never reversible to plaintext.
pub(crate) fn mask_hash_suffix(hash: &TokenHash) -> String {
    let bytes = hash.as_bytes();
    format!("ocp_…{:02x}{:02x}", bytes[30], bytes[31])
}

/// One token list row; never carries plaintext.
#[derive(Clone)]
pub struct TokenRow {
    /// Token id.
    pub id: DownstreamKeyId,
    /// Member-chosen name.
    pub name: String,
    /// Masked display form.
    pub masked: String,
    /// Creation time in unix seconds.
    pub created_at_unix: u64,
    /// Last-use time in unix seconds when known.
    pub last_used_at_unix: Option<u64>,
    /// Whether the token is active.
    pub active: bool,
    /// Whether request-body tracing is enabled for this token.
    pub trace_enabled: bool,
}

/// Lists one member's tokens newest-first, hiding revoked tokens older than
/// the 30-day visibility window of `docs/specs/console/03-member-tokens.md`
/// rule 4.
pub(crate) async fn list_rows<S>(
    storage: &S,
    owner: &UserId,
    now_unix: u64,
) -> Result<Vec<TokenRow>, ConsoleError>
where
    S: AccountStore,
{
    /// Revoked-token visibility window: 30 days in seconds.
    const REVOKED_VISIBLE_SECS: u64 = 30 * 86_400;
    let mut tokens = storage
        .list_tokens(owner)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    tokens.sort_by_key(|token| std::cmp::Reverse(token.created_at_unix()));
    let rows = tokens
        .iter()
        .filter(|token| {
            token.status() == TokenStatus::Active
                || now_unix.saturating_sub(token.created_at_unix()) <= REVOKED_VISIBLE_SECS
        })
        .map(|token| TokenRow {
            id: token.id().clone(),
            name: token.name().as_str().to_owned(),
            masked: mask_hash_suffix(token.hash()),
            created_at_unix: token.created_at_unix(),
            last_used_at_unix: token.last_used_at_unix(),
            active: token.status() == TokenStatus::Active,
            trace_enabled: token.trace_enabled(),
        })
        .collect();
    Ok(rows)
}

fn mint_token(
    owner: &UserId,
    name: TokenName,
    randomness: &(dyn Fn() -> [u8; 32] + Send + Sync),
    now_unix: u64,
) -> Result<(DownstreamToken, PlaintextToken), ConsoleError> {
    let plaintext =
        PlaintextToken::new(token_plaintext(randomness)).map_err(|_| ConsoleError::Backend)?;
    let hash = hash_token(&plaintext);
    let id = DownstreamKeyId::new(opaque_id("ocpkey_", &randomness()));
    let metadata = DownstreamToken::new(
        id,
        owner.clone(),
        name,
        hash,
        TokenStatus::Active,
        now_unix,
        None,
    );
    Ok((metadata, plaintext))
}

/// Creates one self-service token, enforcing the 20-active bound.
///
/// Plaintext exists only in the returned [`TokenCreation`]; storage receives
/// the SHA-256 hash alone.
pub(crate) async fn create<S>(
    storage: &S,
    owner: &UserId,
    name: TokenName,
    randomness: &(dyn Fn() -> [u8; 32] + Send + Sync),
    now_unix: u64,
) -> Result<TokenCreation, ConsoleError>
where
    S: AccountStore,
{
    let existing = storage
        .list_tokens(owner)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let active = existing
        .iter()
        .filter(|token| token.status() == TokenStatus::Active)
        .count();
    if active >= MAX_ACTIVE_TOKENS_PER_MEMBER {
        return Err(ConsoleError::Conflict);
    }
    if existing.iter().any(|token| {
        token.name().as_str() == name.as_str() && token.status() == TokenStatus::Active
    }) {
        return Err(ConsoleError::Conflict);
    }
    let (metadata, plaintext) = mint_token(owner, name, randomness, now_unix)?;
    storage
        .create_token(&metadata)
        .await
        .map_err(|error| match error {
            StorageError::Conflict => ConsoleError::Conflict,
            _ => ConsoleError::Backend,
        })?;
    Ok(TokenCreation::new(metadata, plaintext))
}

/// Regenerates one active token owned by `owner`, atomically revoking the old
/// token and issuing a replacement with the same name.
pub(crate) async fn regenerate<S>(
    storage: &S,
    owner: &UserId,
    token_id: &DownstreamKeyId,
    randomness: &(dyn Fn() -> [u8; 32] + Send + Sync),
    now_unix: u64,
) -> Result<TokenCreation, ConsoleError>
where
    S: AccountStore,
{
    let tokens = storage
        .list_tokens(owner)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let Some(existing) = tokens.iter().find(|token| token.id() == token_id) else {
        return Err(ConsoleError::NotFound);
    };
    if existing.status() == TokenStatus::Revoked {
        return Err(ConsoleError::Conflict);
    }
    let (metadata, plaintext) = mint_token(owner, existing.name().clone(), randomness, now_unix)?;
    storage
        .replace_token(token_id, &metadata)
        .await
        .map_err(|error| match error {
            StorageError::NotFound => ConsoleError::NotFound,
            StorageError::Conflict => ConsoleError::Conflict,
            _ => ConsoleError::Backend,
        })?;
    Ok(TokenCreation::new(metadata, plaintext))
}

/// Revokes one token owned by `owner`.
///
/// `docs/specs/console/03-member-tokens.md` self-service rule 1: members
/// manage only their own tokens. The same path serves admin revocation of
/// another member's token (rule 2): the caller supplies the target owner and
/// ownership is verified against that member's token list before the write.
pub(crate) async fn revoke<S>(
    storage: &S,
    owner: &UserId,
    token: &DownstreamKeyId,
) -> Result<(), ConsoleError>
where
    S: AccountStore,
{
    let tokens = storage
        .list_tokens(owner)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    if !tokens.iter().any(|existing| existing.id() == token) {
        return Err(ConsoleError::NotFound);
    }
    storage
        .revoke_token(token)
        .await
        .map_err(|error| match error {
            StorageError::NotFound => ConsoleError::NotFound,
            _ => ConsoleError::Backend,
        })
}

/// Maps downstream key ids to token names for request-history joins.
pub(crate) async fn token_name_map<S>(
    storage: &S,
    owner: &UserId,
) -> Result<BTreeMap<String, String>, ConsoleError>
where
    S: AccountStore,
{
    let tokens = storage
        .list_tokens(owner)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    Ok(tokens
        .iter()
        .map(|token| {
            (
                token.id().as_str().to_owned(),
                token.name().as_str().to_owned(),
            )
        })
        .collect())
}
