use std::fmt;

/// Translation failure classes; never carry prompt or secret content.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TranslateError {
    /// The downstream request is not valid JSON or misses required shape.
    InvalidRequest,
    /// The request requires a capability without a truthful v1 mapping.
    UnsupportedCapability,
    /// The upstream response is malformed at a required translation boundary.
    MalformedUpstream,
    /// A translated non-streaming response exceeded the explicit buffer bound.
    ResponseTooLarge,
}

impl TranslateError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidRequest => "translation_invalid_request",
            Self::UnsupportedCapability => "translation_unsupported_capability",
            Self::MalformedUpstream => "translation_malformed_upstream",
            Self::ResponseTooLarge => "translation_response_too_large",
        }
    }
}

impl fmt::Display for TranslateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for TranslateError {}
