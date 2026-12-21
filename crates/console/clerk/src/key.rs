//! Clerk publishable-key decoding, secret-key environment check, and
//! Account Portal sign-in URL derivation.

use crate::handshake::encode_query_component;

/// Clerk instance environment encoded in publishable and secret key prefixes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClerkKeyEnv {
    /// Development instance (`pk_test_` / `sk_test_`).
    Test,
    /// Production instance (`pk_live_` / `sk_live_`).
    Live,
}

/// Parsed Clerk publishable key (`pk_test_<base64>` or `pk_live_<base64>`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishableKey {
    env: ClerkKeyEnv,
    frontend_api_host: String,
}

impl PublishableKey {
    /// Parses and validates a Clerk publishable key, extracting its environment
    /// and Frontend API hostname.
    pub fn parse(raw: &str) -> Result<Self, PublishableKeyError> {
        let (env, payload) = if let Some(rest) = raw.strip_prefix("pk_test_") {
            (ClerkKeyEnv::Test, rest)
        } else if let Some(rest) = raw.strip_prefix("pk_live_") {
            (ClerkKeyEnv::Live, rest)
        } else {
            return Err(PublishableKeyError::InvalidPrefix);
        };

        let bytes = decode_base64(payload).ok_or(PublishableKeyError::InvalidBase64)?;
        let decoded = String::from_utf8(bytes).map_err(|_| PublishableKeyError::InvalidBase64)?;
        let host = decoded
            .strip_suffix('$')
            .ok_or(PublishableKeyError::MissingSuffix)?;

        if !valid_hostname(host) {
            return Err(PublishableKeyError::InvalidHost);
        }

        Ok(Self {
            env,
            frontend_api_host: host.to_ascii_lowercase(),
        })
    }

    /// Returns the instance environment (`Test` or `Live`).
    pub fn env(&self) -> ClerkKeyEnv {
        self.env
    }

    /// Returns the decoded Frontend API hostname (lowercase).
    pub fn frontend_api_host(&self) -> &str {
        &self.frontend_api_host
    }

    /// Returns the HTTPS Frontend API origin derived from the hostname.
    pub fn frontend_api_url(&self) -> String {
        format!("https://{}", self.frontend_api_host)
    }
}

/// Publishable key parsing failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PublishableKeyError {
    /// Missing `pk_test_` or `pk_live_` prefix.
    InvalidPrefix,
    /// Payload is not valid padded standard base64 or UTF-8.
    InvalidBase64,
    /// Decoded payload does not end with Clerk's `$` delimiter.
    MissingSuffix,
    /// Decoded hostname is empty or malformed.
    InvalidHost,
}

/// Extracts the environment from a Clerk secret key (`sk_test_...` / `sk_live_...`).
pub fn parse_secret_key_env(raw: &str) -> Option<ClerkKeyEnv> {
    let (env, rest) = if let Some(rest) = raw.strip_prefix("sk_test_") {
        (ClerkKeyEnv::Test, rest)
    } else if let Some(rest) = raw.strip_prefix("sk_live_") {
        (ClerkKeyEnv::Live, rest)
    } else {
        return None;
    };
    if rest.is_empty() || rest.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    Some(env)
}

/// Derives the default Clerk Account Portal sign-in URL from a standard
/// HTTPS Frontend API origin (`clerk.<domain>` or `<slug>.clerk.accounts.dev`),
/// attaching `?redirect_url=<encoded redirect_url>`.
///
/// Returns `None` for non-HTTPS, custom subdomains, or loopback fixtures so
/// callers fail closed when an explicit `OCP_CLERK_SIGN_IN_URL` is needed.
pub fn derive_sign_in_url(frontend_api: &str, redirect_url: &str) -> Option<String> {
    let rest = frontend_api.strip_prefix("https://")?.trim_end_matches('/');
    if rest.is_empty()
        || rest
            .bytes()
            .any(|b| matches!(b, b'/' | b'?' | b'#' | b':' | b'@') || b.is_ascii_whitespace())
    {
        return None;
    }
    let portal_host = portal_host_for(&rest.to_ascii_lowercase())?;

    Some(format!(
        "https://{portal_host}/sign-in?redirect_url={}",
        encode_query_component(redirect_url)
    ))
}

/// Derives the Account Portal host for a standard Clerk Frontend API
/// hostname: `<slug>.clerk.accounts.dev` maps to `<slug>.accounts.dev` and
/// `clerk.<domain>` maps to `accounts.<domain>`. Custom hosts and malformed
/// shapes yield `None` so callers fail closed.
fn portal_host_for(host: &str) -> Option<String> {
    if let Some(slug) = host.strip_suffix(".clerk.accounts.dev") {
        if slug.is_empty() || slug.starts_with('.') || slug.ends_with('.') {
            return None;
        }
        return Some(format!("{slug}.accounts.dev"));
    }
    let domain = host.strip_prefix("clerk.")?;
    if !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.') {
        return None;
    }
    Some(format!("accounts.{domain}"))
}

fn valid_hostname(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && !host.contains("..")
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

pub(crate) fn decode_base64(input: &str) -> Option<Vec<u8>> {
    // Clerk publishable keys carry unpadded base64; accept both padded and
    // unpadded input by restoring the missing `=` trail before decoding.
    let mut bytes = input.as_bytes().to_vec();
    match bytes.len() % 4 {
        0 => {}
        2 => bytes.extend_from_slice(b"=="),
        3 => bytes.push(b'='),
        _ => return None,
    }
    if bytes.is_empty() {
        return None;
    }
    let pad = if bytes.ends_with(b"==") {
        2
    } else if bytes.ends_with(b"=") {
        1
    } else {
        0
    };
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3 - pad);
    let chunk_count = bytes.len() / 4;
    for (idx, chunk) in bytes.chunks_exact(4).enumerate() {
        decode_chunk(chunk, idx + 1 == chunk_count, &mut out)?;
    }
    Some(out)
}

/// Decodes one 4-byte base64 quantum into 1–3 output bytes, appended to
/// `out`. Padding (`=`) is only valid in the final chunk; `==` requires both
/// trailing positions. Returns `None` on any invalid character or padding
/// shape.
fn decode_chunk(chunk: &[u8], is_last: bool, out: &mut Vec<u8>) -> Option<()> {
    let pad_c = is_last && chunk[2] == b'=';
    let pad_d = is_last && chunk[3] == b'=';
    if pad_c && chunk[3] != b'=' {
        return None;
    }
    let a = b64_val(chunk[0])?;
    let b = b64_val(chunk[1])?;
    let c = if pad_c { 0 } else { b64_val(chunk[2])? };
    let d = if pad_d { 0 } else { b64_val(chunk[3])? };
    let word = ((a as u32) << 18) | ((b as u32) << 12) | ((c as u32) << 6) | (d as u32);
    out.push((word >> 16) as u8);
    if !pad_c {
        out.push((word >> 8) as u8);
    }
    if !pad_d {
        out.push(word as u8);
    }
    Some(())
}

fn b64_val(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_publishable_keys() {
        // `clerk.example.test$` (19 bytes -> padded `==`)
        let prod = PublishableKey::parse("pk_live_Y2xlcmsuZXhhbXBsZS50ZXN0JA==").expect("prod pk");
        assert_eq!(prod.env(), ClerkKeyEnv::Live);
        assert_eq!(prod.frontend_api_host(), "clerk.example.test");
        assert_eq!(prod.frontend_api_url(), "https://clerk.example.test");

        // `my-app.clerk.accounts.dev$` (26 bytes -> padded `=`)
        let dev =
            PublishableKey::parse("pk_test_bXktYXBwLmNsZXJrLmFjY291bnRzLmRldiQ=").expect("dev pk");
        assert_eq!(dev.env(), ClerkKeyEnv::Test);
        assert_eq!(dev.frontend_api_host(), "my-app.clerk.accounts.dev");
        assert_eq!(dev.frontend_api_url(), "https://my-app.clerk.accounts.dev");

        // `auth.example.test$` (18 bytes -> unpadded multiple-of-3 length)
        let unpadded =
            PublishableKey::parse("pk_live_YXV0aC5leGFtcGxlLnRlc3Qk").expect("unpadded pk");
        assert_eq!(unpadded.frontend_api_host(), "auth.example.test");

        // Real Clerk keys are unpadded: `open-hagfish-3131.clerk.accounts.dev$`
        // is 37 bytes -> 52 padded base64 chars, shipped without the `==` tail.
        let real =
            PublishableKey::parse("pk_test_b3Blbi1oYWdmaXNoLTMxMzEuY2xlcmsuYWNjb3VudHMuZGV2JA")
                .expect("unpadded real-world pk");
        assert_eq!(real.env(), ClerkKeyEnv::Test);
        assert_eq!(
            real.frontend_api_host(),
            "open-hagfish-3131.clerk.accounts.dev"
        );
        // The same key with the `==` trail restored must parse identically.
        let padded =
            PublishableKey::parse("pk_test_b3Blbi1oYWdmaXNoLTMxMzEuY2xlcmsuYWNjb3VudHMuZGV2JA==")
                .expect("padded real-world pk");
        assert_eq!(padded, real);
    }

    #[test]
    fn rejects_invalid_publishable_keys() {
        assert_eq!(
            PublishableKey::parse("pk_stage_Y2xlcmsuZXhhbXBsZS5jb20k"),
            Err(PublishableKeyError::InvalidPrefix)
        );
        assert_eq!(
            PublishableKey::parse("pk_test_not-base64!"),
            Err(PublishableKeyError::InvalidBase64)
        );
        assert_eq!(
            PublishableKey::parse("pk_test_Y2xlcmsuZXhhbXBsZS5jb20="),
            Err(PublishableKeyError::MissingSuffix)
        );
        // `bad..host$` -> `YmFkLi5ob3N0JA==`
        assert_eq!(
            PublishableKey::parse("pk_test_YmFkLi5ob3N0JA=="),
            Err(PublishableKeyError::InvalidHost)
        );
        // `$` only -> `JA==`
        assert_eq!(
            PublishableKey::parse("pk_test_JA=="),
            Err(PublishableKeyError::InvalidHost)
        );
    }

    #[test]
    fn parses_secret_key_env() {
        assert_eq!(parse_secret_key_env("sk_test_abc"), Some(ClerkKeyEnv::Test));
        assert_eq!(parse_secret_key_env("sk_live_abc"), Some(ClerkKeyEnv::Live));
        assert_eq!(parse_secret_key_env("sk_test_"), None);
        assert_eq!(parse_secret_key_env("sk_live_a b"), None);
        assert_eq!(parse_secret_key_env("plain"), None);
    }

    #[test]
    fn derives_sign_in_urls() {
        assert_eq!(
            derive_sign_in_url("https://clerk.example.com/", "https://console.example.com")
                .as_deref(),
            Some(
                "https://accounts.example.com/sign-in?redirect_url=https%3A%2F%2Fconsole.example.com"
            )
        );
        assert_eq!(
            derive_sign_in_url(
                "https://MY-APP.CLERK.ACCOUNTS.DEV",
                "https://console.example.com"
            )
            .as_deref(),
            Some(
                "https://my-app.accounts.dev/sign-in?redirect_url=https%3A%2F%2Fconsole.example.com"
            )
        );
        assert_eq!(
            derive_sign_in_url("https://auth.example.com", "https://console.example.com"),
            None
        );
        assert_eq!(
            derive_sign_in_url("https://clerk.localhost", "http://127.0.0.1:8081"),
            None
        );
        assert_eq!(
            derive_sign_in_url("http://127.0.0.1:19001", "http://127.0.0.1:8081"),
            None
        );
    }
}
