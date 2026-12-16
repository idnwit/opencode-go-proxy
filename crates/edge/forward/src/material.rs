//! The upstream key-material port: how the forwarder reads the secret each
//! pool key authenticates with.
//!
//! In-process composition reads secrets from storage; the three-service
//! composition receives key material through `POST /internal/pool/sync`
//! (`docs/specs/core/06-account-service.md` pool-sync rule 3) and holds it in
//! memory. The forwarder consumes the port and never knows which mode serves
//! it. Key material is a secret: it never enters logs or error messages.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use ocp_edge_api::ProxyError;
use ocp_storage_contract::KeyPoolStore;

use crate::service::pool_exhausted;

/// Upstream key-material lookup port consumed by the forwarder.
///
/// The returned map is keyed by upstream key id. Implementations never expose
/// material in errors; an unreadable source fails as pool exhaustion because
/// no key can authenticate without its material.
#[allow(
    async_fn_in_trait,
    reason = "native async port traits are intentional workspace contracts"
)]
pub trait KeyMaterialPort {
    /// Returns the key id → plaintext material map for the live pool.
    async fn secrets(&self) -> Result<HashMap<String, String>, ProxyError>;
}

/// In-process material adapter: reads upstream key records from storage.
pub struct StorageKeyMaterial<S> {
    storage: Arc<S>,
}

impl<S> StorageKeyMaterial<S> {
    /// Creates the storage-backed material adapter.
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S> KeyMaterialPort for StorageKeyMaterial<S>
where
    S: KeyPoolStore,
{
    async fn secrets(&self) -> Result<HashMap<String, String>, ProxyError> {
        let keys = self.storage.list_upstream_keys().await.map_err(|error| {
            tracing::warn!(code = error.code(), "upstream key store unreadable");
            pool_exhausted()
        })?;
        Ok(keys
            .into_iter()
            .map(|k| (k.id().as_str().to_owned(), k.secret().expose().to_owned()))
            .collect())
    }
}

/// In-memory material store owned by the pool-sync reconciliation loop.
///
/// The sync loop replaces the full map from the authoritative set each round;
/// the forwarder snapshots it per request. Full replacement is correct
/// because the sync response carries the complete authoritative key set, so
/// removed keys lose their material in the same round they leave the pool.
#[derive(Clone, Default)]
pub struct SharedKeyMaterial {
    inner: Arc<Mutex<HashMap<String, String>>>,
}

impl SharedKeyMaterial {
    /// Creates an empty shared material store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the full material map from one authoritative sync round.
    pub fn replace_all(&self, material: HashMap<String, String>) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = material;
    }

    /// Returns a point-in-time copy of the material map.
    pub fn snapshot(&self) -> HashMap<String, String> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl KeyMaterialPort for SharedKeyMaterial {
    async fn secrets(&self) -> Result<HashMap<String, String>, ProxyError> {
        Ok(self.snapshot())
    }
}

/// Runtime mode selection between the local and remote material adapters;
/// see [`crate::ValidateMode`] for why selection is an enum.
pub enum MaterialMode<L, R> {
    /// Material read from local storage.
    Local(L),
    /// Material held in memory from pool sync.
    Remote(R),
}

impl<L, R> KeyMaterialPort for MaterialMode<L, R>
where
    L: KeyMaterialPort,
    R: KeyMaterialPort,
{
    async fn secrets(&self) -> Result<HashMap<String, String>, ProxyError> {
        match self {
            Self::Local(local) => local.secrets().await,
            Self::Remote(remote) => remote.secrets().await,
        }
    }
}
