// roadmap: RM-A3
//! opencode-go usage extraction extension — the provider-specific half of
//! metering moved out of the provider-neutral pipeline per
//! `docs/architecture/07-provider-plugging.md`.
//!
//! Owns everything the wire payload carries beyond protocol-native fields:
//! the normalized `usage.opencode.tokens` fallback block, the `billing_source`
//! vocabulary, subscription-aware cost resolution, and allowance consumption.
//! Pure extraction over the already-parsed usage JSON; never performs I/O.

use ocp_pipeline_core::ObservedTokens;
use ocp_pipeline_transforms::{CostFields, TokenFills, UsageExtension};
use serde_json::Value;

/// opencode-go usage extension implementing the cost and token rules of
/// `docs/specs/providers/01-opencode-go.md` cost reporting.
pub struct OpenCodeGoUsageExtension;

impl UsageExtension for OpenCodeGoUsageExtension {
    /// Fills token fields still absent after native extraction from the
    /// normalized `usage.opencode.tokens` block. `cache_write` sums
    /// `cache_write_5m` and `cache_write_1h` when only the split buckets
    /// are reported.
    fn fill_tokens(&self, usage: &Value, _native: &ObservedTokens) -> TokenFills {
        let oc_tokens = usage.get("opencode").and_then(|oc| oc.get("tokens"));
        let pick = |key: &str| oc_tokens.and_then(|t| t.get(key)).and_then(Value::as_u64);
        let cache_write = pick("cache_write").or_else(|| {
            let write_5m = pick("cache_write_5m");
            let write_1h = pick("cache_write_1h");
            match (write_5m, write_1h) {
                (None, None) => None,
                (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
            }
        });
        TokenFills {
            input: pick("input"),
            output: pick("output"),
            reasoning: pick("reasoning"),
            cache_read: pick("cache_read"),
            cache_write,
        }
    }

    /// Resolves the recorded cost per `docs/specs/core/04-metering.md` cost
    /// normalization rule 1: the first non-zero of `opencode.cost` then
    /// top-level `cost` wins; under subscription billing (`go`/`go-plus`) a
    /// zero `cost` is a billing-routing artifact rather than consumption
    /// truth, so a non-zero `list_cost` is recorded instead. Under
    /// `free`/`byok` or absent billing source the zero is truthful and the
    /// plain fallback chain applies.
    fn cost_fields(
        &self,
        usage: &Value,
        _model: Option<&str>,
        _tokens: &ObservedTokens,
    ) -> CostFields {
        let opencode = usage.get("opencode");
        let billing_source = opencode
            .and_then(|oc| oc.get("billing_source"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let oc_cost = opencode.and_then(|oc| oc.get("cost")).and_then(cost_lexeme);
        let top_cost = usage.get("cost").and_then(cost_lexeme);
        let list_cost = opencode
            .and_then(|oc| oc.get("list_cost"))
            .and_then(cost_lexeme);
        let cost = resolve_cost(oc_cost, top_cost, list_cost, billing_source.as_deref());
        let allowance = opencode
            .and_then(|oc| oc.get("allowance"))
            .and_then(cost_lexeme);
        CostFields {
            cost_lexeme: cost.map(str::to_owned),
            billing_source,
            allowance_lexeme: allowance.map(str::to_owned),
        }
    }
}

/// Renders a JSON number as its exact observed lexeme.
fn cost_lexeme(value: &Value) -> Option<&str> {
    match value {
        Value::Number(number) => Some(number.as_str()),
        _ => None,
    }
}

/// Whether a decimal lexeme carries any non-zero digit — `"0"`, `"0.0"`, and
/// `"0.00"` are all zero regardless of formatting.
fn lexeme_nonzero(lexeme: &str) -> bool {
    lexeme.bytes().any(|b| (b'1'..=b'9').contains(&b))
}

fn resolve_cost<'a>(
    oc_cost: Option<&'a str>,
    top_cost: Option<&'a str>,
    list_cost: Option<&'a str>,
    billing_source: Option<&str>,
) -> Option<&'a str> {
    for candidate in [oc_cost, top_cost].into_iter().flatten() {
        if lexeme_nonzero(candidate) {
            return Some(candidate);
        }
    }
    let subscription = matches!(billing_source, Some("go") | Some("go-plus"));
    if subscription && let Some(list) = list_cost.filter(|l| lexeme_nonzero(l)) {
        return Some(list);
    }
    oc_cost.or(top_cost).or(list_cost)
}
