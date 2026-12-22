//! Provider-neutral browser sign-in vocabulary of the identity port.
//!
//! The transport carries browser state in and redirects or cookies out; which
//! cookie or query names matter, and which URL refreshes a session, is known
//! only to the identity adapter.

/// The browser state of one console request that an identity provider may read.
///
/// It carries credentials, so it implements neither `Debug` nor `Display`.
pub struct BrowserRequest {
    cookies: Vec<String>,
    query: Option<String>,
    url: String,
}

impl BrowserRequest {
    /// Captures the raw `Cookie` header values, the raw query string, and the
    /// absolute public URL to return to after sign-in.
    pub fn new(cookies: Vec<String>, query: Option<String>, url: String) -> Self {
        Self {
            cookies,
            query,
            url,
        }
    }

    /// Returns one named non-empty cookie value.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies
            .iter()
            .flat_map(|header| header.split(';'))
            .find_map(|part| named_value(part.trim(), name))
    }

    /// Returns one named non-empty raw query parameter value.
    pub fn query_param(&self, name: &str) -> Option<&str> {
        self.query
            .as_deref()?
            .split('&')
            .find_map(|pair| named_value(pair, name))
    }

    /// Returns the absolute URL of this request.
    pub fn url(&self) -> &str {
        &self.url
    }
}

fn named_value<'a>(pair: &'a str, name: &str) -> Option<&'a str> {
    pair.strip_prefix(name)?
        .strip_prefix('=')
        .filter(|value| !value.is_empty())
}

/// Why a presented session was not accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RejectedSession {
    /// The session is genuine but outside its validity window.
    Expired,
    /// The session failed verification.
    Invalid,
}

/// Where an unauthenticated browser goes next.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SignInStep {
    /// The provider can refresh the session silently at this URL.
    Redirect(String),
    /// No session of any kind: show the sign-in page.
    SignIn,
}

/// A provider sign-in callback the adapter verified.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompletedSignIn {
    set_cookies: Vec<String>,
    return_to: Option<String>,
}

impl CompletedSignIn {
    /// Creates the outcome from sanitized `Set-Cookie` directives and the
    /// return URL cleaned of provider parameters; `None` when no session was
    /// issued.
    pub fn new(set_cookies: Vec<String>, return_to: Option<String>) -> Self {
        Self {
            set_cookies,
            return_to,
        }
    }

    /// Returns the `Set-Cookie` directives to emit, in order.
    pub fn set_cookies(&self) -> &[String] {
        &self.set_cookies
    }

    /// Returns the cleaned return URL, or `None` to show the sign-in page.
    pub fn return_to(&self) -> Option<&str> {
        self.return_to.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_request_reads_exact_non_empty_names() {
        let request = BrowserRequest::new(
            vec!["a=1; sid=; sid_old=x".to_owned(), "b=2;sid=y=z".to_owned()],
            Some("p=&pp=1&p=2".to_owned()),
            "https://console.test/?p=2".to_owned(),
        );
        assert_eq!(request.cookie("a"), Some("1"), "case=first header");
        assert_eq!(request.cookie("b"), Some("2"), "case=second header");
        assert_eq!(request.cookie("sid"), Some("y=z"), "case=empty skipped");
        assert_eq!(request.cookie("c"), None, "case=absent");
        assert_eq!(request.query_param("p"), Some("2"), "case=query");
        assert_eq!(request.query_param("q"), None, "case=query absent");
        assert_eq!(request.url(), "https://console.test/?p=2");
    }
}
