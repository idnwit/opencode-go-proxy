use reqwest::Url;

/// Returns the base URL without trailing slashes, or `None` when it is not
/// structurally valid.
///
/// Validation is structural only: `http` and `https` are both accepted
/// because transport security is the deployer's concern (TLS termination,
/// private networks), not config enforcement. Userinfo, query, and fragment
/// components never belong in a service base URL.
pub fn normalize_base_url(base_url: &str) -> Option<String> {
    let url = Url::parse(base_url).ok()?;
    let scheme_ok = matches!(url.scheme(), "http" | "https");
    let surprises = !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some();
    if !scheme_ok || url.host_str().is_none() || surprises {
        return None;
    }
    Some(base_url.trim_end_matches('/').to_owned())
}

/// Returns whether a user agent is non-empty and free of control bytes.
pub fn is_valid_user_agent(user_agent: &str) -> bool {
    !user_agent.is_empty()
        && user_agent
            .bytes()
            .all(|b| (0x20..=0x7e).contains(&b) || b >= 0x80)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_urls_normalize_or_reject() {
        let cases = [
            ("https://host/go/", Some("https://host/go")),
            ("http://127.0.0.1:8009", Some("http://127.0.0.1:8009")),
            ("http://[::1]:9//", Some("http://[::1]:9")),
            ("ftp://host", None),
            ("host/path", None),
            ("https://user@host", None),
            ("https://user:pass@host", None),
            ("https://host/?token=x", None),
            ("https://host/#frag", None),
        ];
        for (input, want) in cases {
            assert_eq!(normalize_base_url(input).as_deref(), want, "case={input}");
        }
    }

    #[test]
    fn user_agents_reject_empty_and_control_bytes() {
        for (input, want) in [
            ("ocp/1", true),
            ("ocp é", true),
            ("", false),
            ("a\nb", false),
            ("a\u{7f}", false),
        ] {
            assert_eq!(is_valid_user_agent(input), want, "case={input:?}");
        }
    }
}
