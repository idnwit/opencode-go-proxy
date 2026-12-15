//! Secret and id generation from injected randomness.
//!
//! The deterministic-core rule (`verification.md`) forbids unseeded
//! randomness in logic: every byte here comes from the caller-supplied
//! closure. Production wiring must inject a cryptographically secure source;
//! tests inject fixed byte sequences.

/// Lowercase alphanumeric alphabet for downstream token bodies.
///
/// `docs/specs/core/03-accounts.md`: tokens are `ocp_` plus 32 lowercase
/// alphanumeric characters.
const TOKEN_ALPHABET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// Minimum upstream key body length accepted at the boundary.
///
/// The upstream credential shape is `oc_sk_…` (`docs/specs/core/00-glossary.md`)
/// without a fixed length; the boundary rejects shorter bodies as truncated
/// or mistyped rather than storing a useless credential.
const MIN_UPSTREAM_KEY_BODY_LEN: usize = 16;

/// Maps random bytes into the lowercase alphanumeric token alphabet.
///
/// Bytes are reduced modulo 36, which carries a slight modulo bias; the
/// entropy margin of 256 bits of input over 32 positions keeps this
/// acceptable for the bootstrap. `TBD: confirm entropy target` in
/// `docs/specs/core/03-accounts.md` tracks the final shape decision.
pub fn token_body(bytes: &[u8; 32]) -> String {
    bytes
        .iter()
        .map(|byte| TOKEN_ALPHABET[usize::from(*byte) % 36] as char)
        .collect()
}

/// Builds a downstream token plaintext candidate from random bytes.
pub fn token_plaintext(bytes: &[u8; 32]) -> String {
    format!("ocp_{}", token_body(bytes))
}

/// Builds an opaque id as `<prefix>` plus 32 lowercase hex characters.
pub fn opaque_id(prefix: &str, bytes: &[u8; 32]) -> String {
    let mut id = String::with_capacity(prefix.len() + 64);
    id.push_str(prefix);
    for byte in bytes {
        id.push_str(&format!("{byte:02x}"));
    }
    id
}

/// Returns whether a string has the upstream key wire shape: `oc_sk_`
/// followed by a reasonable-length alphanumeric body.
///
/// The exact upstream length is unspecified; the boundary accepts
/// alphanumeric bodies of at least [`MIN_UPSTREAM_KEY_BODY_LEN`] characters
/// plus `-` and `_` separators, and rejects everything else closed.
pub fn valid_upstream_key_shape(value: &str) -> bool {
    let Some(body) = value.strip_prefix("oc_sk_") else {
        return false;
    };
    body.len() >= MIN_UPSTREAM_KEY_BODY_LEN
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_body_is_lowercase_alnum() {
        let bytes = [0xABu8; 32];
        let body = token_body(&bytes);
        assert_eq!(body.len(), 32);
        assert!(
            body.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        );
    }

    #[test]
    fn upstream_key_shape_validation() {
        assert!(valid_upstream_key_shape("oc_sk_abcdefghijklmnop"));
        assert!(valid_upstream_key_shape("oc_sk_abcd1234-EFGH_ijkl"));
        let cases = [
            ("", "empty"),
            ("oc_sk_", "no body"),
            ("oc_sk_short", "too short"),
            ("ocpk_abcdefghijklmnop", "wrong prefix"),
            ("oc_sk_abcdefghijklmn p", "whitespace"),
        ];
        for (value, case) in cases {
            assert!(!valid_upstream_key_shape(value), "case={case}");
        }
    }
}
