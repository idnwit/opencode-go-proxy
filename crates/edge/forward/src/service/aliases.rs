//! Alias-facing forwarding helpers: catalog model parsing and priced-model
//! snapshots for the console.

use std::collections::BTreeSet;

use ocp_kernel_keypool::KeyId;
use ocp_upstream_contract::{PricedModel, UpstreamClient};
use serde_json::Value;

use super::Forwarder;
use crate::material::KeyMaterialPort;
use crate::validate::ValidatePort;

/// Parses a provider catalog payload into its model ids.
///
/// `None` means unknown: malformed bytes or a payload without a `data` array
/// never exclude a target. A known catalog with an empty array excludes every
/// id it does not list.
pub(crate) fn parse_catalog_models(bytes: &[u8]) -> Option<BTreeSet<String>> {
    let value = serde_json::from_slice::<Value>(bytes).ok()?;
    let entries = value["data"].as_array()?;
    Some(
        entries
            .iter()
            .filter_map(|entry| entry["id"].as_str().map(str::to_owned))
            .collect(),
    )
}

impl<U, V, K> Forwarder<U, V, K>
where
    U: UpstreamClient,
    V: ValidatePort,
    K: KeyMaterialPort,
{
    /// Returns the latest priced-model catalog entries observed for one key:
    /// display data for the console key detail screen. A key without a
    /// successful poll carries none.
    pub fn priced_models_for_key(&self, key: &KeyId) -> Vec<PricedModel> {
        self.priced_models
            .read()
            .get(key.as_str())
            .cloned()
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use ocp_kernel_keypool::catalog_permits;

    use super::parse_catalog_models;

    #[test]
    fn known_catalog_filters_only_listed_ids() {
        let catalog = br#"{"data":[{"id":"a"},{"id":"b"}]}"#;
        let known = parse_catalog_models(catalog);
        assert!(catalog_permits(None, "x"), "case=unknown-never-excludes");
        assert!(catalog_permits(known.as_ref(), "a"), "case=listed");
        assert!(
            !catalog_permits(known.as_ref(), "c"),
            "case=missing-excludes"
        );
        assert!(
            parse_catalog_models(b"not json").is_none(),
            "case=malformed-is-unknown"
        );
        let empty = parse_catalog_models(br#"{"data":[]}"#);
        assert!(!catalog_permits(empty.as_ref(), "c"), "case=empty-known");
    }
}
