// roadmap: RM-A6
//! DeepSeek usage extraction extension implementing
//! `docs/specs/providers/02-deepseek.md` cost reporting: responses never
//! carry cost, so the extension computes it from the price list with exact
//! decimal arithmetic. Native protocol fields already carry every token
//! count the price model needs, so `fill_tokens` stays the identity default.
//!
//! Cache pricing reads the hit/miss split: `prompt_cache_hit_tokens` (with
//! the OpenAI-standard `prompt_tokens_details.cached_tokens` as fallback)
//! bills at the hit rate; the remainder of `prompt_tokens` bills at the miss
//! rate. For the Anthropic family, cache-read bills at the hit rate and the
//! remaining input (including cache creation) at the miss rate.

use std::sync::Arc;

use ocp_pipeline_core::ObservedTokens;
use ocp_pipeline_transforms::{CostFields, TokenFills, UsageExtension};
use serde_json::Value;

use crate::price::{PriceList, is_peak_unix};

/// DeepSeek usage extension: price-list cost completion.
///
/// The clock is injected because peak/off-peak selection is time-dependent
/// and deterministic-core purity forbids reading the wall clock inside the
/// extraction path.
pub struct DeepSeekUsageExtension {
    price_list: PriceList,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl DeepSeekUsageExtension {
    /// Creates the extension over one price list and a unix-seconds clock.
    pub fn new(price_list: PriceList, clock: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        Self { price_list, clock }
    }

    /// Creates the extension with the published rate card.
    pub fn with_published_prices(clock: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        Self::new(PriceList::published(), clock)
    }
}

impl UsageExtension for DeepSeekUsageExtension {
    fn fill_tokens(&self, usage: &Value, _native: &ObservedTokens) -> TokenFills {
        // Anthropic-shaped payloads report cache reads in the native field
        // already. Chat Completions payloads do too through the mirrored
        // `prompt_tokens_details.cached_tokens` — except payload variants
        // that carry only the DeepSeek-specific top-level split, which the
        // neutral extraction never reads. That one gap is provider behavior
        // and fills here.
        let cache_read = usage.get("prompt_cache_hit_tokens").and_then(Value::as_u64);
        TokenFills {
            cache_read,
            ..TokenFills::default()
        }
    }

    fn cost_fields(
        &self,
        usage: &Value,
        model: Option<&str>,
        tokens: &ObservedTokens,
    ) -> CostFields {
        let Some(model) = model else {
            return CostFields::default();
        };
        let (Some(input), Some(output)) = (tokens.input(), tokens.output()) else {
            return CostFields::default();
        };
        let Some(cache_read) = tokens.cache_read() else {
            return CostFields::default();
        };
        // The hit/miss split depends on the family: Chat Completions usage
        // counts cache hits inside prompt_tokens, while Anthropic usage
        // reports input_tokens excluding cached tokens. Both interpretations
        // agree once the split is derived from the payload itself: whenever
        // the deepseek-specific hit counter exists, hit+miss = prompt_tokens;
        // otherwise input already excludes the cache-read portion.
        let (hit, miss) = if usage.get("prompt_tokens").is_some()
            || usage.get("input_tokens_details").is_some()
        {
            (cache_read, input.saturating_sub(cache_read))
        } else {
            (
                cache_read,
                input.saturating_add(tokens.cache_write().unwrap_or(0)),
            )
        };
        let peak = is_peak_unix((self.clock)());
        let cost = self.price_list.cost_lexeme(model, peak, hit, miss, output);
        CostFields {
            cost_lexeme: cost,
            // DeepSeek has no billing-source or allowance vocabulary
            // (`docs/specs/providers/02-deepseek.md` cost rule 5).
            billing_source: None,
            allowance_lexeme: None,
        }
    }
}
