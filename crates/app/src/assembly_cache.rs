//! Provider assemblies reused across pool-sync rounds.
//!
//! Every sync response carries the full key set, mostly unchanged. Building a
//! client per key per round would drop its warm upstream connections every
//! interval, so an assembly lives until its key changes or disappears.

use std::collections::{HashMap, HashSet};

use ocp_internal_api::{AuthoritativeKeyWire, KeyMaterial};
use ocp_pipeline_transforms::SharedUsageExtension;
use ocp_upstream_contract::ProviderConfigError;

use crate::provider_registry::ProviderAssemblyConfig;
use crate::shared_upstream::SharedUpstream;

/// One key's assembly plus the exact inputs it was built from.
struct CachedAssembly {
    provider: String,
    material: KeyMaterial,
    config_json: Option<String>,
    client: SharedUpstream,
    extension: SharedUsageExtension,
}

impl CachedAssembly {
    fn built_from(&self, key: &AuthoritativeKeyWire) -> bool {
        self.provider == key.provider()
            && self.material == *key.material()
            && self.config_json.as_deref() == key.config_json()
    }
}

/// Assemblies by key id, owned by the pool-sync loop alone.
///
/// Holds key material, so it deliberately implements no `Debug`.
pub(crate) struct AssemblyCache {
    config: ProviderAssemblyConfig,
    entries: HashMap<String, CachedAssembly>,
}

impl AssemblyCache {
    pub(crate) fn new(config: ProviderAssemblyConfig) -> Self {
        Self {
            config,
            entries: HashMap::new(),
        }
    }

    /// Returns the key's assembly, building it only when its provider,
    /// material, or config changed since the last round.
    pub(crate) fn assemble(
        &mut self,
        key: &AuthoritativeKeyWire,
    ) -> Result<(SharedUpstream, SharedUsageExtension), ProviderConfigError> {
        if let Some(cached) = self.entries.get(key.key_id())
            && cached.built_from(key)
        {
            return Ok((cached.client.clone(), cached.extension.clone()));
        }
        self.entries.remove(key.key_id());
        let (client, extension) = self.config.assemble(
            key.provider(),
            key.material().expose(),
            key.config_json().unwrap_or("{}"),
        )?;
        self.entries.insert(
            key.key_id().to_owned(),
            CachedAssembly {
                provider: key.provider().to_owned(),
                material: key.material().clone(),
                config_json: key.config_json().map(str::to_owned),
                client: client.clone(),
                extension: extension.clone(),
            },
        );
        Ok((client, extension))
    }

    /// Drops every assembly, and its key material, whose key left the
    /// authoritative set.
    pub(crate) fn retain_keys(&mut self, keys: &[AuthoritativeKeyWire]) {
        let current: HashSet<&str> = keys.iter().map(AuthoritativeKeyWire::key_id).collect();
        self.entries
            .retain(|key_id, _| current.contains(key_id.as_str()));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn cache() -> AssemblyCache {
        AssemblyCache::new(ProviderAssemblyConfig {
            opencode_base_url: "http://127.0.0.1:1".to_owned(),
            deepseek_base_url: "http://127.0.0.1:1".to_owned(),
            local_openai_base_url: "http://127.0.0.1:1".to_owned(),
            user_agent: "test".to_owned(),
        })
    }

    fn key(provider: &str, material: &str, config: &str) -> AuthoritativeKeyWire {
        AuthoritativeKeyWire::new(
            "key-1".to_owned(),
            KeyMaterial::new(material.to_owned()),
            true,
            None,
        )
        .with_provider(provider.to_owned())
        .with_config_json(Some(config.to_owned()))
    }

    /// The DeepSeek extension is allocated per assembly, so its address tells
    /// a reused assembly from a rebuilt one.
    fn assembled(cache: &mut AssemblyCache, key: &AuthoritativeKeyWire) -> SharedUsageExtension {
        cache.assemble(key).expect("valid key").1
    }

    #[test]
    fn assembly_is_rebuilt_only_when_its_inputs_change() {
        let base = key("deepseek", "sk-cache-material-0001", "{}");
        let changes = [
            ("unchanged", base.clone(), true),
            (
                "enablement-only",
                base.clone().with_trace_enabled(true),
                true,
            ),
            (
                "material",
                key("deepseek", "sk-cache-material-0002", "{}"),
                false,
            ),
            (
                "config",
                key(
                    "deepseek",
                    "sk-cache-material-0001",
                    r#"{"base_url":"http://127.0.0.1:2"}"#,
                ),
                false,
            ),
            (
                "provider",
                key("local-openai", "sk-cache-material-0001", "{}"),
                false,
            ),
        ];
        for (name, changed, reused) in changes {
            let mut cache = cache();
            let first = assembled(&mut cache, &base);
            let second = assembled(&mut cache, &changed);
            assert_eq!(
                Arc::as_ptr(&first).cast::<()>() == Arc::as_ptr(&second).cast::<()>(),
                reused,
                "case={name}"
            );
        }
    }

    #[test]
    fn invalid_and_vanished_keys_leave_no_material_behind() {
        let mut cache = cache();
        let valid = key("deepseek", "sk-cache-material-0001", "{}");
        assembled(&mut cache, &valid);
        let invalid = key("deepseek", "sk-cache-material-0001", "not json");
        assert!(cache.assemble(&invalid).is_err(), "case=invalid");
        assert!(cache.entries.is_empty(), "case=invalid-evicts");

        assembled(&mut cache, &valid);
        cache.retain_keys(std::slice::from_ref(&valid));
        assert_eq!(cache.entries.len(), 1, "case=present-kept");
        cache.retain_keys(&[]);
        assert!(cache.entries.is_empty(), "case=vanished-dropped");
    }
}
