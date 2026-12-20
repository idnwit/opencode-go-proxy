//! Parsing of the `GET /v1/models` catalog payload for free-model detection.
//!
//! Rules documented in docs/specs/providers/01-opencode-go.md ("Model catalog").

use std::collections::HashSet;

use ocp_upstream_contract::UpstreamError;
use serde::Deserialize;

#[derive(Deserialize)]
struct CatalogEnvelope {
    data: Vec<CatalogModel>,
}

#[derive(Deserialize)]
struct CatalogModel {
    id: String,
    cost: Option<ModelCost>,
}

#[derive(Deserialize)]
struct ModelCost {
    text: Option<TextCost>,
}

#[derive(Deserialize)]
struct TextCost {
    input: Option<PriceEntry>,
    output: Option<PriceEntry>,
}

#[derive(Deserialize)]
struct PriceEntry {
    price: Option<f64>,
}

fn is_zero_price(entry: Option<&PriceEntry>) -> bool {
    entry
        .and_then(|p| p.price)
        .is_some_and(|price| price.is_finite() && price == 0.0)
}

/// Extracts free model IDs from a `GET /v1/models` JSON payload.
///
/// A model ID is included iff `id` is non-empty and both `cost.text.input.price`
/// and `cost.text.output.price` are `0.0`. Models missing `cost`, `cost.text`, or
/// either `price` are treated as paid and excluded.
pub(crate) fn parse_free_models(body: &[u8]) -> Result<HashSet<String>, UpstreamError> {
    let envelope: CatalogEnvelope =
        serde_json::from_slice(body).map_err(|_| UpstreamError::MalformedResponse)?;
    let mut free = HashSet::new();
    for model in envelope.data {
        if model.id.is_empty() {
            continue;
        }
        let Some(text) = model.cost.as_ref().and_then(|c| c.text.as_ref()) else {
            continue;
        };
        if is_zero_price(text.input.as_ref()) && is_zero_price(text.output.as_ref()) {
            free.insert(model.id);
        }
    }
    Ok(free)
}

#[cfg(test)]
mod catalog_free_tests {
    use super::*;

    #[test]
    fn free_model_is_included() {
        let payload = br#"{
            "data": [
                {
                    "id": "free-int",
                    "cost": {"text": {"input": {"price": 0}, "output": {"price": 0}}}
                },
                {
                    "id": "free-float",
                    "cost": {"text": {"input": {"price": 0.0}, "output": {"price": 0.0}}}
                }
            ]
        }"#;
        let got = parse_free_models(payload).expect("valid catalog");
        let want = HashSet::from(["free-int".to_string(), "free-float".to_string()]);
        assert_eq!(got, want, "case=free_models_included");
    }

    #[test]
    fn paid_models_are_excluded() {
        let payload = br#"{
            "data": [
                {
                    "id": "paid-input",
                    "cost": {"text": {"input": {"price": 0.5}, "output": {"price": 0}}}
                },
                {
                    "id": "paid-output",
                    "cost": {"text": {"input": {"price": 0}, "output": {"price": 1.25}}}
                },
                {
                    "id": "paid-both",
                    "cost": {"text": {"input": {"price": 3.0}, "output": {"price": 15.0}}}
                }
            ]
        }"#;
        let got = parse_free_models(payload).expect("valid catalog");
        assert!(got.is_empty(), "case=paid_models_excluded got={got:?}");
    }

    #[test]
    fn models_missing_cost_or_text_or_price_are_excluded() {
        let payload = br#"{
            "data": [
                {"id": "no-cost"},
                {"id": "null-cost", "cost": null},
                {"id": "no-text", "cost": {}},
                {"id": "no-input", "cost": {"text": {"output": {"price": 0}}}},
                {"id": "no-output", "cost": {"text": {"input": {"price": 0}}}},
                {"id": "no-price", "cost": {"text": {"input": {}, "output": {"price": 0}}}},
                {"id": "", "cost": {"text": {"input": {"price": 0}, "output": {"price": 0}}}}
            ]
        }"#;
        let got = parse_free_models(payload).expect("valid catalog");
        assert!(got.is_empty(), "case=missing_cost_excluded got={got:?}");
    }

    #[test]
    fn malformed_json_returns_malformed_response() {
        for (name, payload) in [
            ("not_json", br#"<html>oops</html>"#.as_slice()),
            ("missing_data", br#"{}"#.as_slice()),
            ("data_not_array", br#"{"data": {}}"#.as_slice()),
        ] {
            let err = parse_free_models(payload).expect_err("expected error");
            assert_eq!(err, UpstreamError::MalformedResponse, "case={name}");
        }
    }
}

/// Trims insignificant trailing zeros: `0.0` renders as `0`, `1.10` as
/// `1.1`. Pure display normalization of one and the same decimal value.
fn normalize_lexeme(lexeme: &str) -> String {
    if !lexeme.contains('.') {
        return lexeme.to_owned();
    }
    let trimmed = lexeme.trim_end_matches('0').trim_end_matches('.');
    trimmed.to_owned()
}

/// Parses the catalog payload into the provider-neutral priced-model view of
/// `docs/specs/core/08-provider-routing.md`. opencode-go carries prices in
/// its catalog, so entries derive entirely from the payload; the flat rates
/// apply at all hours. Prices convert to per-million lexemes without binary
/// floating point in the output: the payload's decimal notation is preserved
/// by scaling the lexeme, not the number.
pub fn parse_priced_models(body: &[u8]) -> Vec<ocp_upstream_contract::PricedModel> {
    use ocp_upstream_contract::{ModelPricing, PriceRate, PricedModel};
    let Ok(envelope) = serde_json::from_slice::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for model in envelope["data"].as_array().into_iter().flatten() {
        let Some(id) = model["id"].as_str() else {
            continue;
        };
        let text = &model["cost"]["text"];
        let rate = |pointer: &str| -> Option<PriceRate> {
            let node = pointer.split('/').fold(text, |node, key| &node[key]);
            // Catalog prices are already per million tokens (verified
            // against live `list_cost` arithmetic); the lexeme passes through
            // untouched — `Number`'s display is the shortest round-trip
            // decimal, so no binary floating-point error reaches the output.
            let lexeme = node.as_f64().map(|_| node.to_string())?;
            Some(PriceRate::flat(normalize_lexeme(&lexeme)))
        };
        let pricing = ModelPricing {
            input: rate("input/price"),
            cache_read: rate("input/cache/read"),
            output: rate("output/price"),
        };
        let pricing =
            (pricing.input.is_some() || pricing.cache_read.is_some() || pricing.output.is_some())
                .then_some(pricing);
        out.push(PricedModel::new(
            id.to_owned(),
            model["name"].as_str().map(str::to_owned),
            pricing,
        ));
    }
    out
}

#[cfg(test)]
mod catalog_priced_tests {
    use super::*;

    #[test]
    fn priced_models_parse_real_shape() {
        let body = br#"{"object":"list","data":[
            {"id":"muse-large","name":"Muse Large","cost":{"text":{"input":{"price":0.0,"cache":{"read":0.0}},"output":{"price":0.0}}}},
            {"id":"deepseek-v4","name":"DeepSeek V4","cost":{"text":{"input":{"price":0.27,"cache":{"read":0.07}},"output":{"price":1.1}}}}
        ]}"#;
        let models = parse_priced_models(body);
        assert_eq!(models.len(), 2, "case=both entries");
        let paid = &models[1];
        assert_eq!(paid.id(), "deepseek-v4");
        let pricing = paid.pricing().expect("pricing");
        assert_eq!(pricing.input.as_ref().expect("input").peak(), "0.27");
        assert_eq!(pricing.cache_read.as_ref().expect("cache").peak(), "0.07");
        assert_eq!(pricing.output.as_ref().expect("output").peak(), "1.1");
        assert!(
            pricing.input.as_ref().expect("input").offpeak().is_none(),
            "case=flat rate"
        );
        let free = &models[0];
        assert_eq!(
            free.pricing()
                .and_then(|p| p.input.as_ref())
                .map(|r| r.peak()),
            Some("0"),
            "case=free model zero price"
        );
    }

    #[test]
    fn priced_models_tolerate_missing_cost() {
        let body = br#"{"object":"list","data":[{"id":"bare"}]}"#;
        let models = parse_priced_models(body);
        assert_eq!(models.len(), 1);
        assert!(models[0].pricing().is_none(), "case=no pricing invented");
    }
}
