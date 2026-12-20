// roadmap: priced-model catalog
//! The priced-model catalog view of `docs/specs/providers/02-deepseek.md`:
//! catalog ids plus the published price list hardcoded in the adapter, with
//! per-key configured overrides replacing the matching published rates.

use ocp_upstream_contract::{ModelPricing, PriceRate, PricedModel};

use crate::price::PriceList;

/// Parses the catalog payload into the provider-neutral priced-model view.
/// The price list arrives already merged — published rate card plus the
/// key's configured overrides — so display and cost completion can never
/// diverge. Catalog entries without any known rate keep absent pricing;
/// models absent from the catalog never appear, however much the adapter
/// knows their price.
pub(crate) fn priced_models(body: &[u8], prices: &PriceList) -> Vec<PricedModel> {
    let Ok(envelope) = serde_json::from_slice::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for model in envelope["data"].as_array().into_iter().flatten() {
        let Some(id) = model["id"].as_str() else {
            continue;
        };
        let pricing = prices.price_for(id).map(|p| ModelPricing {
            input: Some(PriceRate::split(
                p.miss_peak.clone(),
                p.miss_offpeak.clone(),
            )),
            cache_read: Some(PriceRate::split(p.hit_peak.clone(), p.hit_offpeak.clone())),
            output: Some(PriceRate::split(
                p.output_peak.clone(),
                p.output_offpeak.clone(),
            )),
        });
        out.push(PricedModel::new(
            id.to_owned(),
            model["name"].as_str().map(str::to_owned),
            pricing,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prices(json: &str) -> PriceList {
        crate::config::DeepSeekKeyConfig::parse(json)
            .expect("config")
            .price_list()
    }

    const CATALOG: &[u8] = br#"{"object":"list","data":[
        {"id":"deepseek-flash","object":"model","name":"DeepSeek-V4.1-Flash"},
        {"id":"deepseek-v4-pro","object":"model"},
        {"id":"unknown-future-model","object":"model"}
    ]}"#;

    #[test]
    fn published_rates_attach_with_peak_split() {
        let models = priced_models(CATALOG, &prices("{}"));
        let flash = &models[0];
        let pricing = flash.pricing().expect("pricing");
        assert_eq!(pricing.input.as_ref().expect("input").peak(), "0.30");
        assert_eq!(
            pricing.input.as_ref().expect("input").offpeak(),
            Some("0.15")
        );
        assert_eq!(pricing.cache_read.as_ref().expect("hit").peak(), "0.006");
        assert_eq!(
            pricing.output.as_ref().expect("output").offpeak(),
            Some("0.60")
        );
        assert!(
            models[2].pricing().is_none(),
            "case=unknown model keeps absent pricing, never invented"
        );
    }

    #[test]
    fn configured_override_replaces_published() {
        let json = r#"{"prices":{"deepseek-flash":{"hit_peak":"0.1","hit_offpeak":"0.1","miss_peak":"1","miss_offpeak":"1","output_peak":"2","output_offpeak":"2"}}}"#;
        let models = priced_models(CATALOG, &prices(json));
        let pricing = models[0].pricing().expect("pricing");
        assert_eq!(pricing.input.as_ref().expect("input").peak(), "1");
        assert_eq!(
            pricing.output.as_ref().expect("output").offpeak(),
            Some("2")
        );
    }
}
