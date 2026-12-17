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
mod tests {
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
