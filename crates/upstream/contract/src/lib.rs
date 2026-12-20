#![doc = include_str!("../README.md")]

use std::collections::HashSet;
use std::fmt;
use std::future::Future;

/// A provider credential used only for upstream authentication.
pub struct UpstreamCredential {
    value: String,
}

impl UpstreamCredential {
    /// Creates a redacting credential wrapper.
    pub fn new(value: String) -> Self {
        Self { value }
    }

    /// Returns the credential only for injection into the matching upstream request.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for UpstreamCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UpstreamCredential(<redacted>)")
    }
}

/// One outbound HTTP header after hop-by-hop removal.
pub struct UpstreamHeader {
    name: String,
    value: String,
}

impl UpstreamHeader {
    /// Creates an outbound header.
    pub fn new(name: String, value: String) -> Self {
        Self { name, value }
    }

    /// Returns the header name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Returns the header value.
    pub fn value(&self) -> &str {
        &self.value
    }
}

/// A pass-through upstream request.
pub struct UpstreamRequest {
    path: String,
    headers: Vec<UpstreamHeader>,
    body: Vec<u8>,
    session_id: String,
    user_agent: String,
}

impl UpstreamRequest {
    /// Creates a validated pass-through upstream request.
    pub fn new(
        path: String,
        headers: Vec<UpstreamHeader>,
        body: Vec<u8>,
        session_id: String,
        user_agent: String,
    ) -> Result<Self, UpstreamError> {
        if !path.starts_with('/') {
            return Err(UpstreamError::MalformedResponse);
        }
        let valid_value = |v: &str| {
            v.bytes()
                .all(|b| b == b'\t' || (0x20..=0x7e).contains(&b) || b >= 0x80)
        };
        let valid_name = |n: &str| {
            !n.is_empty()
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-!#$%&'*+-.^_`|~".contains(&b))
        };
        let headers_ok = headers
            .iter()
            .all(|h| valid_name(h.name()) && valid_value(h.value()));
        if !headers_ok || !valid_value(&session_id) || !valid_value(&user_agent) {
            return Err(UpstreamError::MalformedResponse);
        }
        Ok(Self {
            path,
            headers,
            body,
            session_id,
            user_agent,
        })
    }

    /// Returns the upstream path.
    pub fn path(&self) -> &str {
        &self.path
    }
    /// Returns outbound non-credential headers.
    pub fn headers(&self) -> &[UpstreamHeader] {
        &self.headers
    }
    /// Returns the exact request body bytes.
    pub fn body(&self) -> &[u8] {
        &self.body
    }
    /// Returns the opencode session id.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    /// Returns the chained user agent.
    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }
}

/// Response metadata available before streaming body chunks.
pub struct UpstreamResponseHead {
    status: u16,
    headers: Vec<UpstreamHeader>,
}

impl UpstreamResponseHead {
    /// Creates response metadata.
    pub fn new(status: u16, headers: Vec<UpstreamHeader>) -> Self {
        Self { status, headers }
    }

    /// Returns the upstream status code.
    pub fn status(&self) -> u16 {
        self.status
    }
    /// Returns upstream response headers.
    pub fn headers(&self) -> &[UpstreamHeader] {
        &self.headers
    }
}

/// One provider quota meter observation.
pub struct UpstreamMeter {
    rate_limited: bool,
    percent: u8,
    resets_at_unix: u64,
}

impl UpstreamMeter {
    /// Creates one meter observation.
    pub fn new(rate_limited: bool, percent: u8, resets_at_unix: u64) -> Self {
        Self {
            rate_limited,
            percent,
            resets_at_unix,
        }
    }

    /// Returns whether the meter is rate-limited.
    pub fn rate_limited(&self) -> bool {
        self.rate_limited
    }
    /// Returns the reported percentage.
    pub fn percent(&self) -> u8 {
        self.percent
    }
    /// Returns the reset instant.
    pub fn resets_at_unix(&self) -> u64 {
        self.resets_at_unix
    }
}

pub struct UpstreamAvailability {
    pub available: bool,
    pub balances: Vec<(String, String)>,
}

/// Provider quota meters for one upstream credential.
pub struct UpstreamUsage {
    rolling: Option<UpstreamMeter>,
    weekly: Option<UpstreamMeter>,
    monthly: Option<UpstreamMeter>,
    availability: Option<UpstreamAvailability>,
}

impl UpstreamUsage {
    pub fn with_availability(mut self, availability: UpstreamAvailability) -> Self {
        self.availability = Some(availability);
        self
    }

    pub fn availability(&self) -> Option<&UpstreamAvailability> {
        self.availability.as_ref()
    }

    /// Creates a provider usage snapshot.
    pub fn new(
        rolling: Option<UpstreamMeter>,
        weekly: Option<UpstreamMeter>,
        monthly: Option<UpstreamMeter>,
    ) -> Self {
        Self {
            rolling,
            weekly,
            monthly,
            availability: None,
        }
    }

    /// Returns the rolling meter.
    pub fn rolling(&self) -> Option<&UpstreamMeter> {
        self.rolling.as_ref()
    }
    /// Returns the weekly meter.
    pub fn weekly(&self) -> Option<&UpstreamMeter> {
        self.weekly.as_ref()
    }
    /// Returns the monthly meter.
    pub fn monthly(&self) -> Option<&UpstreamMeter> {
        self.monthly.as_ref()
    }
}

/// A byte-identical pass-through model catalog payload.
pub struct ModelCatalog {
    bytes: Vec<u8>,
}

impl ModelCatalog {
    /// Creates a catalog payload.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    /// Returns the exact provider payload bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// One rate dimension of a model's display pricing: exact decimal lexemes
/// in USD per million tokens, optionally split into peak and off-peak rates
/// (`docs/specs/core/08-provider-routing.md` priced-model catalog).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PriceRate {
    peak: String,
    offpeak: Option<String>,
}

impl PriceRate {
    /// Creates a single-rate dimension applying at all hours.
    pub fn flat(rate: String) -> Self {
        Self {
            peak: rate,
            offpeak: None,
        }
    }

    /// Creates a rate dimension split into peak and off-peak rates.
    pub fn split(peak: String, offpeak: String) -> Self {
        Self {
            peak,
            offpeak: Some(offpeak),
        }
    }

    /// Returns the peak or only rate lexeme.
    pub fn peak(&self) -> &str {
        &self.peak
    }

    /// Returns the off-peak rate lexeme when the dimension splits by hour.
    pub fn offpeak(&self) -> Option<&str> {
        self.offpeak.as_deref()
    }
}

/// The display pricing of one catalog model. Dimensions are independent:
/// a provider that cannot know one leaves it absent, and the console never
/// invents it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ModelPricing {
    /// Non-cached or cache-miss input tokens.
    pub input: Option<PriceRate>,
    /// Cache-read input tokens.
    pub cache_read: Option<PriceRate>,
    /// Output tokens.
    pub output: Option<PriceRate>,
}

/// One normalized catalog entry for display: the provider-neutral view of
/// `docs/specs/core/08-provider-routing.md` priced-model catalog. Entries
/// are display data only; routing, eligibility, and metering never read them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PricedModel {
    id: String,
    name: Option<String>,
    pricing: Option<ModelPricing>,
}

impl PricedModel {
    /// Creates one entry.
    pub fn new(id: String, name: Option<String>, pricing: Option<ModelPricing>) -> Self {
        Self { id, name, pricing }
    }

    /// Returns the provider-native model id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the display name when the catalog carries one.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Returns the pricing, when the provider knows any rate.
    pub fn pricing(&self) -> Option<&ModelPricing> {
        self.pricing.as_ref()
    }
}

/// One live upstream response body exchange.
pub trait UpstreamExchange {
    /// Reads the next upstream body chunk in order.
    fn next_chunk(&mut self)
    -> impl Future<Output = Result<Option<Vec<u8>>, UpstreamError>> + Send;

    /// Cancels the upstream response stream.
    fn cancel(self) -> impl Future<Output = Result<(), UpstreamError>> + Send;
}

/// Provider-neutral upstream client port.
pub trait UpstreamClient {
    /// The live exchange type returned by this client.
    type Exchange: UpstreamExchange;

    /// Opens one pass-through inference exchange.
    fn open_exchange(
        &self,
        request: UpstreamRequest,
        credential: &UpstreamCredential,
    ) -> impl Future<Output = Result<(UpstreamResponseHead, Self::Exchange), UpstreamError>> + Send;

    /// Parses catalog bytes into the normalized priced-model display view of
    /// `docs/specs/core/08-provider-routing.md`. The client owns every input
    /// the parse needs — catalog-derived prices, published rate cards, key
    /// config overrides — so the caller stays provider-neutral. The default
    /// yields no entries: a provider without a catalog view displays nothing
    /// rather than inventing data.
    fn priced_models(
        &self,
        _credential: &UpstreamCredential,
        _catalog_bytes: &[u8],
    ) -> Vec<PricedModel> {
        Vec::new()
    }

    /// Reads the provider model catalog.
    fn model_catalog(
        &self,
        credential: &UpstreamCredential,
    ) -> impl Future<Output = Result<ModelCatalog, UpstreamError>> + Send;

    /// Reads provider quota meters for one credential.
    fn usage(
        &self,
        credential: &UpstreamCredential,
    ) -> impl Future<Output = Result<UpstreamUsage, UpstreamError>> + Send;

    /// Returns the set of free model IDs advertised in the provider catalog.
    fn free_models(
        &self,
        credential: &UpstreamCredential,
    ) -> impl Future<Output = Result<HashSet<String>, UpstreamError>> + Send {
        let _ = credential;
        async { Ok(HashSet::new()) }
    }
}

/// Upstream transport and provider error classes; never secret-bearing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpstreamError {
    /// The upstream could not be reached.
    Unreachable,
    /// The upstream response was malformed at a required boundary.
    MalformedResponse,
    /// The upstream rejected the credential.
    InvalidCredential,
    /// The upstream rate-limited the credential.
    RateLimited,
    /// The upstream returned a server error.
    ServerError,
    /// The exchange was cancelled before completion.
    Cancelled,
}

impl UpstreamError {
    /// Returns the stable error class used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unreachable => "upstream_unreachable",
            Self::MalformedResponse => "malformed_upstream_response",
            Self::InvalidCredential => "invalid_upstream_credential",
            Self::RateLimited => "upstream_rate_limited",
            Self::ServerError => "upstream_server_error",
            Self::Cancelled => "upstream_cancelled",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProviderDefinition {
    pub id: String,
    pub name: String,
    pub schema_json: String,
    pub supports_balance: bool,
    /// Whether the provider's Chat Completions streams withhold the final
    /// usage chunk unless asked (`docs/specs/core/08-provider-routing.md`
    /// ingress capabilities): the proxy injects
    /// `stream_options.include_usage` only for declaring providers.
    pub stream_usage_injection: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProviderConfigError;

pub trait ProviderCatalog: Send + Sync {
    fn definitions(&self) -> Vec<ProviderDefinition>;
    fn validate(
        &self,
        provider: &str,
        credential: &str,
        config_json: &str,
    ) -> Result<(), ProviderConfigError>;
}
