//! Pure reconciliation decisions between runtime and authoritative keys.

use ocp_internal_api::{AuthoritativeKeyWire, DisableCauseWire};
use ocp_kernel_keypool::{DisableReason, KeyId, KeyLifecycle, KeyPool, KeyStatus};

/// One pool mutation reconciling runtime state toward the authoritative set.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReconcileOp {
    /// The key enters the pool; it seeds active and enablement ops follow.
    Add(KeyId),
    /// The key leaves the pool entirely; sticky sessions rebind on their
    /// next request exactly as if the key had failed upstream.
    Remove(KeyId),
    /// Operator or latched-cause enablement applies to a pooled key.
    SetEnabled(KeyId, bool),
    /// Operator free-model eligibility applies to a pooled key.
    SetFreeModelsEnabled(KeyId, bool),
    /// Clears only the runtime invalid-credential latch of a pooled key.
    ClearInvalidCredential(KeyId),
}

/// Computes the operations converging the runtime pool to one authoritative
/// key set.
///
/// Rules from `docs/specs/core/06-account-service.md` pool-sync rule 5:
/// cause-disabled applies as disabled until told otherwise; enablement is
/// authoritative both ways, so a key the service reports enabled resumes —
/// including the explicit admin re-enable that clears an invalid-credential
/// latch. Keys already in the desired state yield no operation, which keeps
/// cooldown state untouched: enablement ops only ever fire on lifecycle
/// transitions, never on active or cooling keys.
pub fn reconcile_ops(
    current: &[KeyStatus],
    authoritative: &[AuthoritativeKeyWire],
) -> Vec<ReconcileOp> {
    let mut ops = Vec::new();
    for status in current {
        let known = authoritative
            .iter()
            .any(|key| key.key_id() == status.key_id().as_str());
        if !known {
            ops.push(ReconcileOp::Remove(status.key_id().clone()));
        }
    }
    for key in authoritative {
        match current.iter().find(|s| s.key_id().as_str() == key.key_id()) {
            None => ops.extend(ops_for_new_key(key)),
            Some(status) => ops.extend(ops_for_existing_key(key, status)),
        }
    }
    ops
}

/// The effective authoritative disablement of one key.
///
/// The invalid-credential latch: the proxy applies cause-disabled as
/// disabled until the service reports enablement again, which only an
/// explicit admin re-enable produces.
fn authoritatively_disabled(key: &AuthoritativeKeyWire) -> bool {
    let invalid_cause = key.disable_cause() == Some(DisableCauseWire::InvalidCredential);
    !key.enabled() || invalid_cause
}

/// Operations converging a key absent from the runtime pool: it enters, and
/// non-default enablement applies on top of the active seed state.
fn ops_for_new_key(key: &AuthoritativeKeyWire) -> Vec<ReconcileOp> {
    let id = KeyId::new(key.key_id());
    let mut ops = vec![ReconcileOp::Add(id.clone())];
    if authoritatively_disabled(key) {
        ops.push(ReconcileOp::SetEnabled(id.clone(), false));
    }
    if !key.free_models_enabled() {
        ops.push(ReconcileOp::SetFreeModelsEnabled(id, false));
    }
    ops
}

/// The enablement operation reconciling one pooled key toward its
/// authoritative state, or `None` when the lifecycle already matches.
fn enablement_op(
    key: &AuthoritativeKeyWire,
    status: &KeyStatus,
    id: &KeyId,
) -> Option<ReconcileOp> {
    let invalid_cause = key.disable_cause() == Some(DisableCauseWire::InvalidCredential);
    let disabled = authoritatively_disabled(key);
    let manual_cause = disabled && !invalid_cause;
    let currently_disabled = status.lifecycle() == KeyLifecycle::Disabled;
    let invalid_latched = status.disabled_reason() == Some(DisableReason::InvalidCredential);
    if key.enabled() && key.clear_invalid_credential() && invalid_latched {
        return Some(ReconcileOp::ClearInvalidCredential(id.clone()));
    }
    if disabled && (!currently_disabled || (manual_cause && invalid_latched)) {
        // A manual disable replaces a local invalid-credential latch so the
        // operator sees the authoritative cause.
        return Some(ReconcileOp::SetEnabled(id.clone(), false));
    }
    if !disabled && currently_disabled {
        return Some(ReconcileOp::SetEnabled(id.clone(), true));
    }
    None
}

/// Operations converging one pooled key: enablement transitions plus
/// free-model eligibility drift.
fn ops_for_existing_key(key: &AuthoritativeKeyWire, status: &KeyStatus) -> Vec<ReconcileOp> {
    let id = KeyId::new(key.key_id());
    let mut ops = Vec::new();
    if let Some(op) = enablement_op(key, status, &id) {
        ops.push(op);
    }
    if status.free_models_enabled() != key.free_models_enabled() {
        ops.push(ReconcileOp::SetFreeModelsEnabled(
            id,
            key.free_models_enabled(),
        ));
    }
    ops
}

/// Applies one reconciliation operation set to the pool.
///
/// Unknown-key errors are impossible by construction (operations derive from
/// live statuses of this same pool) and are logged rather than silently
/// dropped; a duplicate add is idempotent success for the running pool.
pub(crate) fn apply_ops(pool: &mut KeyPool, ops: &[ReconcileOp]) {
    for op in ops {
        let result = match op {
            ReconcileOp::Add(id) => pool.add_key(id.clone()),
            ReconcileOp::Remove(id) => pool.remove_key(id),
            ReconcileOp::SetEnabled(id, enabled) => pool.set_enabled(id, *enabled),
            ReconcileOp::SetFreeModelsEnabled(id, enabled) => {
                pool.set_free_models_enabled(id, *enabled)
            }
            ReconcileOp::ClearInvalidCredential(id) => pool.clear_invalid_credential(id),
        };
        if let Err(error) = result {
            tracing::warn!(code = error.code(), "pool reconciliation op rejected");
        }
    }
}
