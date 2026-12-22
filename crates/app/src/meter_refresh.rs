//! Operator-requested meter refreshes, run beside the pool-sync loop.
//!
//! `docs/specs/core/06-account-service.md` pool-sync rule 7. The poll reaches
//! a provider that may hang for its whole timeout, and key disables and alias
//! changes must not wait for it, so the sync loop never awaits a refresh.

use std::collections::BTreeSet;
use std::sync::Arc;

use tokio::task::JoinHandle;

use crate::ProductionForwarder;

/// Single-flight refresh runner owned by the pool-sync loop.
///
/// At most one refresh task exists. Requests arriving meanwhile wait in a
/// deduplicated set of key ids, bounded by the number of stored keys, and
/// start with the first round after the running task ends.
#[derive(Default)]
pub(crate) struct MeterRefresh {
    running: Option<JoinHandle<()>>,
    waiting: BTreeSet<String>,
}

impl MeterRefresh {
    /// Queues `key_ids` and starts a refresh unless one is still running.
    /// Call it every round, also without new ids, so waiting ones start.
    ///
    /// Every partition forwarder receives the same list; keys outside a
    /// partition are skipped there.
    pub(crate) fn request(
        &mut self,
        forwarders: &[(String, Arc<ProductionForwarder>)],
        key_ids: &[String],
    ) {
        self.waiting.extend(key_ids.iter().cloned());
        let busy = self
            .running
            .as_ref()
            .is_some_and(|task| !task.is_finished());
        if busy || self.waiting.is_empty() {
            return;
        }
        let key_ids: Vec<String> = std::mem::take(&mut self.waiting).into_iter().collect();
        let forwarders = forwarders.to_vec();
        self.running = Some(tokio::spawn(async move {
            for (_, forwarder) in &forwarders {
                forwarder.refresh_meters_now(&key_ids).await;
            }
        }));
    }
}
