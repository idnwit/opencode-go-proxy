//! Price-list model for DeepSeek cost computation.
//!
//! Prices are exact-decimal dollar amounts per million tokens, per
//! `docs/specs/providers/02-deepseek.md` cost reporting. Each rate is a
//! peak/off-peak pair; the adapter picks by UTC time at metering. Defaults
//! are the published rate card of the spec and operators override them
//! through per-key provider config without a proxy upgrade.

use std::collections::BTreeMap;

use crate::decimal::Decimal;

/// Price-list validation failures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PriceListError {
    /// A price lexeme is not valid plain decimal notation.
    MalformedLexeme,
}

/// One model's exact-decimal prices per million tokens.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelPrice {
    /// Input cache-hit price lexeme, peak hours.
    pub hit_peak: String,
    /// Input cache-hit price lexeme, off-peak hours.
    pub hit_offpeak: String,
    /// Input cache-miss price lexeme, peak hours.
    pub miss_peak: String,
    /// Input cache-miss price lexeme, off-peak hours.
    pub miss_offpeak: String,
    /// Output price lexeme, peak hours.
    pub output_peak: String,
    /// Output price lexeme, off-peak hours.
    pub output_offpeak: String,
}

impl ModelPrice {
    /// Parses all six lexemes, rejecting malformed config.
    pub(crate) fn validate(&self) -> Result<(), PriceListError> {
        for lexeme in [
            &self.hit_peak,
            &self.hit_offpeak,
            &self.miss_peak,
            &self.miss_offpeak,
            &self.output_peak,
            &self.output_offpeak,
        ] {
            Decimal::parse(lexeme).ok_or(PriceListError::MalformedLexeme)?;
        }
        Ok(())
    }
}

/// The provider price list: per-model rates with a fallback for models the
/// operator has not priced. Models absent from the list produce absent cost,
/// never guessed cost (`docs/specs/core/04-metering.md` partial-facts rule).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PriceList {
    models: BTreeMap<String, ModelPrice>,
}

impl PriceList {
    /// The published rate card of `docs/specs/providers/02-deepseek.md` at
    /// spec-fetch time (USD per million tokens, peak / off-peak).
    pub fn published() -> Self {
        let price =
            |hit_p: &str, hit_o: &str, miss_p: &str, miss_o: &str, out_p: &str, out_o: &str| {
                ModelPrice {
                    hit_peak: hit_p.to_owned(),
                    hit_offpeak: hit_o.to_owned(),
                    miss_peak: miss_p.to_owned(),
                    miss_offpeak: miss_o.to_owned(),
                    output_peak: out_p.to_owned(),
                    output_offpeak: out_o.to_owned(),
                }
            };
        let mut models = BTreeMap::new();
        models.insert(
            "deepseek-flash".to_owned(),
            price("0.006", "0.003", "0.30", "0.15", "1.20", "0.60"),
        );
        models.insert(
            "deepseek-v4-pro".to_owned(),
            price("0.044", "0.022", "1.32", "0.66", "3.96", "1.98"),
        );
        Self { models }
    }

    /// Overrides or inserts one model price.
    pub(crate) fn with_model(mut self, model: impl Into<String>, price: ModelPrice) -> Self {
        self.models.insert(model.into(), price);
        self
    }

    /// Returns the price entry for one model, when configured.
    pub(crate) fn price_for(&self, model: &str) -> Option<&ModelPrice> {
        self.models.get(model)
    }

    /// Computes the exact cost lexeme for one exchange:
    /// `hit_tokens` and `miss_tokens` bill at their input rates, output at
    /// the output rate, each divided by a million. Returns `None` when the
    /// model is unpriced or arithmetic overflows (never in practice).
    pub fn cost_lexeme(
        &self,
        model: &str,
        peak: bool,
        hit_tokens: u64,
        miss_tokens: u64,
        output_tokens: u64,
    ) -> Option<String> {
        let price = self.price_for(model)?;
        let pick = |peak_lexeme: &str, offpeak_lexeme: &str| {
            Decimal::parse(if peak { peak_lexeme } else { offpeak_lexeme })
        };
        let hit_rate = pick(&price.hit_peak, &price.hit_offpeak)?;
        let miss_rate = pick(&price.miss_peak, &price.miss_offpeak)?;
        let out_rate = pick(&price.output_peak, &price.output_offpeak)?;
        let hit_cost = hit_rate.times_u64(hit_tokens)?;
        let miss_cost = miss_rate.times_u64(miss_tokens)?;
        let out_cost = out_rate.times_u64(output_tokens)?;
        let total = hit_cost.plus(miss_cost)?.plus(out_cost)?.div_pow10(6);
        Some(total.render())
    }
}

/// Whether a unix timestamp (seconds) falls inside DeepSeek peak hours:
/// 01:00–04:00 and 06:00–10:00 UTC, Monday through Friday. Chinese public
/// holidays are not modeled (`docs/specs/providers/02-deepseek.md` cost
/// rule 3) — cost is an estimate within that uncertainty.
pub(crate) fn is_peak_unix(now_unix: u64) -> bool {
    let day_seconds = now_unix % 86_400;
    let days_since_epoch = now_unix / 86_400;
    // 1970-01-01 was a Thursday (weekday index 4 with Monday = 1).
    let weekday = ((days_since_epoch + 3) % 7) + 1;
    let weekend = weekday >= 6;
    if weekend {
        return false;
    }
    let peak_morning = (3_600..14_400).contains(&day_seconds);
    let peak_day = (21_600..36_000).contains(&day_seconds);
    peak_morning || peak_day
}

#[cfg(test)]
mod tests {
    use super::{PriceList, is_peak_unix};

    #[test]
    fn published_flash_cost_exact() {
        // Off-peak flash: 10 hit + 32 miss + 7 output tokens.
        // (10×0.003 + 32×0.15 + 7×0.60) / 1e6 = (0.03 + 4.8 + 4.2) / 1e6 = 0.00000903
        let list = PriceList::published();
        let cost = list
            .cost_lexeme("deepseek-flash", false, 10, 32, 7)
            .unwrap();
        assert_eq!(cost, "0.00000903");
    }

    #[test]
    fn peak_rates_double_offpeak() {
        let list = PriceList::published();
        let offpeak = list
            .cost_lexeme("deepseek-flash", false, 0, 1000, 1000)
            .unwrap();
        let peak = list
            .cost_lexeme("deepseek-flash", true, 0, 1000, 1000)
            .unwrap();
        assert_eq!(offpeak, "0.00075");
        assert_eq!(peak, "0.0015");
    }

    #[test]
    fn unpriced_model_yields_no_cost() {
        let list = PriceList::published();
        assert!(list.cost_lexeme("unknown-model", true, 1, 1, 1).is_none());
    }

    #[test]
    fn peak_detection_weekday_windows() {
        // 2026-12-14T00:00:00Z is a Monday (unix 1797206400).
        let monday_00utc = 1_797_206_400_u64;
        assert!(
            is_peak_unix(monday_00utc + 2 * 3_600),
            "02:00 Monday is peak"
        );
        assert!(
            !is_peak_unix(monday_00utc + 5 * 3_600),
            "05:00 Monday is off-peak"
        );
        assert!(
            is_peak_unix(monday_00utc + 7 * 3_600),
            "07:00 Monday is peak"
        );
        assert!(
            !is_peak_unix(monday_00utc + 11 * 3_600),
            "11:00 Monday is off-peak"
        );
        let saturday = monday_00utc + 5 * 86_400;
        assert!(
            !is_peak_unix(saturday + 2 * 3_600),
            "Saturday is always off-peak"
        );
    }
}
