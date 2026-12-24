//! Tests for the model-alias console invariants of
//! `docs/specs/console/08-model-aliases.md`.

use std::collections::{HashMap, HashSet};

use ocp_kernel_accounts::UserId;
use ocp_kernel_keypool::{
    KeyId, KeyLifecycle, KeyPoolError, KeyStatus, UnixSeconds, UpstreamMeters,
};
use ocp_storage_contract::{
    AliasAuditEntry, AliasChange, AliasStore, AliasTarget, KeyPoolStore, StoredAlias,
    StoredUpstreamKey, UpstreamKeySecret,
};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::PricedModel;

use super::*;
use crate::ConsoleError;
use crate::pool::PoolRuntime;

#[derive(Default)]
struct TestPool {
    statuses: Vec<KeyStatus>,
    models: HashMap<KeyId, Vec<PricedModel>>,
    free_models: HashMap<String, HashSet<String>>,
    last_known: bool,
}

impl PoolRuntime for TestPool {
    fn statuses(&self, _now: UnixSeconds) -> Vec<KeyStatus> {
        self.statuses.clone()
    }
    fn set_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn set_free_models_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn remove_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn update_meters(&self, _key: &KeyId, _meters: UpstreamMeters) {}
    fn priced_models(&self, key: &KeyId) -> Vec<PricedModel> {
        self.models.get(key).cloned().unwrap_or_default()
    }
    fn last_known(&self) -> bool {
        self.last_known
    }
    fn free_models(&self, provider: &str) -> HashSet<String> {
        self.free_models.get(provider).cloned().unwrap_or_default()
    }
}

fn admin() -> UserId {
    UserId::new("admin-1")
}

/// Seeds one alias through the transactional create path.
async fn seed_alias(storage: &InMemoryStorage, alias: &StoredAlias) {
    let audit = AliasAuditEntry::new(
        format!("seed-{}", alias.id()),
        alias.id(),
        "seed",
        vec![],
        alias.targets().to_vec(),
        alias.updated_at_unix(),
    )
    .unwrap();
    storage
        .apply_alias_change(AliasChange::Create(alias.clone()), audit)
        .await
        .unwrap();
}

async fn seed_key(storage: &InMemoryStorage, id: &str, provider: &str) {
    let key = StoredUpstreamKey::new(
        KeyId::new(id),
        UpstreamKeySecret::new(format!("oc_sk_secret_{id}_000000")),
        true,
        1,
    )
    .with_provider(provider.to_owned());
    storage.upsert_upstream_key(&key).await.expect("seed key");
}

fn status(key: &str, lifecycle: KeyLifecycle) -> KeyStatus {
    KeyStatus::new(
        KeyId::new(key),
        lifecycle,
        3,
        UpstreamMeters::new(None, None, None),
    )
}

fn model(id: &str) -> PricedModel {
    PricedModel::new(id.to_owned(), None, None)
}

#[tokio::test]
async fn create_alias_validates_id_provider_collision_and_uniqueness() {
    let storage = InMemoryStorage::new();
    let providers = vec!["opencode-go".to_owned()];
    assert_eq!(
        create_alias(&storage, &providers, &admin(), "opencode-go", "a1", 10).await,
        Err(ConsoleError::InvalidInput),
        "case=provider-id-shadow-rejected"
    );
    assert_eq!(
        create_alias(&storage, &providers, &admin(), "bad/id", "a2", 10).await,
        Err(ConsoleError::InvalidInput),
        "case=slash-rejected"
    );
    for reserved in [".", "..", " fast "] {
        assert_eq!(
            create_alias(&storage, &providers, &admin(), reserved, "a2b", 10).await,
            Err(ConsoleError::InvalidInput),
            "case=reserved-or-surrounding-whitespace {reserved:?}"
        );
    }
    create_alias(&storage, &providers, &admin(), "fast", "a3", 10)
        .await
        .expect("create");
    assert_eq!(
        create_alias(&storage, &providers, &admin(), "fast", "a4", 11).await,
        Err(ConsoleError::Conflict),
        "case=duplicate-id"
    );
    let stored = storage.find_alias("fast").await.unwrap().unwrap();
    assert!(stored.is_draft(), "case=created-as-draft");
    let audit = storage.list_alias_audit("fast").await.unwrap();
    assert_eq!(audit.len(), 1, "case=create-audited");
    assert_eq!(audit[0].admin_id(), "admin-1");
}

#[tokio::test]
async fn add_target_rejects_unknown_provider_missing_model_duplicate_and_bounds() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", "p").await;
    let mut pool = TestPool {
        statuses: vec![status("k1", KeyLifecycle::Active)],
        ..Default::default()
    };
    pool.models.insert(
        KeyId::new("k1"),
        (0..16).map(|index| model(&format!("m{index}"))).collect(),
    );
    let providers = vec!["p".to_owned()];
    create_alias(&storage, &providers, &admin(), "fast", "a1", 10)
        .await
        .expect("create");

    let target = |provider: &str, model: &str, weight| {
        AliasTarget::new(provider, model, weight).expect("target shape")
    };
    assert_eq!(
        add_target(
            &storage,
            &pool,
            &providers,
            &admin(),
            "fast",
            target("q", "m0", 1),
            "x",
            11
        )
        .await,
        Err(ConsoleError::InvalidInput),
        "case=unknown-provider"
    );
    assert_eq!(
        add_target(
            &storage,
            &pool,
            &providers,
            &admin(),
            "fast",
            target("p", "nope", 1),
            "x",
            11
        )
        .await,
        Err(ConsoleError::InvalidInput),
        "case=unknown-model"
    );
    assert_eq!(
        add_target(
            &storage,
            &pool,
            &providers,
            &admin(),
            "fast",
            target("p", "m0", 0),
            "x",
            11
        )
        .await,
        Err(ConsoleError::InvalidInput),
        "case=all-zero-weights"
    );
    add_target(
        &storage,
        &pool,
        &providers,
        &admin(),
        "fast",
        target("p", "m0", 1),
        "x",
        11,
    )
    .await
    .expect("first target");
    assert_eq!(
        add_target(
            &storage,
            &pool,
            &providers,
            &admin(),
            "fast",
            target("p", "m0", 5),
            "x",
            12
        )
        .await,
        Err(ConsoleError::Conflict),
        "case=duplicate-target"
    );
    for index in 1..16 {
        add_target(
            &storage,
            &pool,
            &providers,
            &admin(),
            "fast",
            target("p", &format!("m{index}"), 1),
            &format!("x{index}"),
            12 + index as u64,
        )
        .await
        .expect("within bound");
    }
    assert_eq!(
        add_target(
            &storage,
            &pool,
            &providers,
            &admin(),
            "fast",
            target("p", "m15", 1),
            "x",
            40
        )
        .await,
        Err(ConsoleError::InvalidInput),
        "case=more-than-16"
    );
}

#[tokio::test]
async fn mutations_append_audit_entries_and_delete_audits_removal() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", "p").await;
    let mut pool = TestPool {
        statuses: vec![status("k1", KeyLifecycle::Active)],
        ..Default::default()
    };
    pool.models.insert(KeyId::new("k1"), vec![model("m")]);
    let providers = vec!["p".to_owned()];
    create_alias(&storage, &providers, &admin(), "fast", "a1", 10)
        .await
        .expect("create");
    add_target(
        &storage,
        &pool,
        &providers,
        &admin(),
        "fast",
        AliasTarget::new("p", "m", 1).unwrap(),
        "a2",
        11,
    )
    .await
    .expect("add");
    edit_target(
        &storage,
        &admin(),
        "fast",
        "p",
        "m",
        |target| target.with_weight(9),
        "a3",
        12,
    )
    .await
    .expect("weight");
    remove_target(&storage, &admin(), "fast", "p", "m", "a4", 13)
        .await
        .expect("remove");
    delete_alias(&storage, &admin(), "fast", "a5", 14)
        .await
        .expect("delete");

    let audit = storage.list_alias_audit("fast").await.unwrap();
    assert_eq!(audit.len(), 5, "case=one-entry-per-mutation");
    assert_eq!(audit[0].at_unix(), 14, "case=newest-first");
    assert!(audit[0].new_targets().is_empty(), "case=delete-audited");
    assert_eq!(audit[1].old_targets().len(), 1, "case=remove-audited");
    assert_eq!(audit[2].new_targets()[0].weight(), 9, "case=weight-audited");
    assert_eq!(audit[3].old_targets().len(), 0, "case=add-audited");
    assert!(storage.find_alias("fast").await.unwrap().is_none());
}

#[tokio::test]
async fn views_renormalize_effective_share_over_available_targets() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", "p").await;
    seed_key(&storage, "k2", "q").await;
    let alias = StoredAlias::new(
        "fast",
        vec![
            AliasTarget::new("p", "a", 70).unwrap(),
            AliasTarget::new("q", "b", 30).unwrap(),
        ],
        1,
        1,
    )
    .unwrap();
    seed_alias(&storage, &alias).await;
    let providers = vec!["p".to_owned(), "q".to_owned()];

    let mut pool = TestPool {
        statuses: vec![
            status("k1", KeyLifecycle::Active),
            status("k2", KeyLifecycle::Cooldown),
        ],
        ..Default::default()
    };
    pool.models.insert(KeyId::new("k1"), vec![model("a")]);
    pool.models.insert(KeyId::new("k2"), vec![model("b")]);
    let view = alias_detail(&storage, &pool, &providers, "fast", 10)
        .await
        .expect("detail");
    assert_eq!(view.targets[0].availability, TargetAvailability::Available);
    assert_eq!(
        view.targets[0].effective_share,
        Some(100),
        "case=renormalized"
    );
    assert_eq!(
        view.targets[1].availability,
        TargetAvailability::Unavailable
    );
    assert_eq!(
        view.targets[1].effective_share,
        Some(0),
        "case: excluded share"
    );

    pool.statuses = vec![
        status("k1", KeyLifecycle::Active),
        status("k2", KeyLifecycle::Active),
    ];
    let view = alias_detail(&storage, &pool, &providers, "fast", 10)
        .await
        .expect("detail");
    assert_eq!(view.targets[0].effective_share, Some(70), "case=weighted");
    assert_eq!(view.targets[1].effective_share, Some(30), "case=weighted");
}

#[tokio::test]
async fn zero_weight_renders_drain_and_missing_runtime_is_unknown() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", "p").await;
    let alias = StoredAlias::new(
        "fast",
        vec![
            AliasTarget::new("p", "a", 0).unwrap(),
            AliasTarget::new("p", "b", 5).unwrap(),
        ],
        1,
        1,
    )
    .unwrap();
    seed_alias(&storage, &alias).await;
    let pool = TestPool::default();
    let view = alias_detail(&storage, &pool, &["p".to_owned()], "fast", 10)
        .await
        .expect("detail");
    assert_eq!(view.targets[0].effective_share, None, "case=zero-drains");
    assert_eq!(view.targets[0].availability, TargetAvailability::Unknown);
    assert_eq!(view.targets[0].availability.label(), "—", "case=never-zero");
    assert_eq!(view.targets[0].pinned_sessions, None, "case=pinned-unknown");
}

#[tokio::test]
async fn rate_limited_meters_make_target_unavailable_like_the_proxy() {
    use ocp_kernel_keypool::{MeterSnapshot, MeterStatus, UpstreamMeters};

    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", "p").await;
    let alias = StoredAlias::new(
        "fast",
        vec![
            AliasTarget::new("p", "a", 100).unwrap(),
            AliasTarget::new("p", "free-a", 1).unwrap(),
        ],
        1,
        1,
    )
    .unwrap();
    seed_alias(&storage, &alias).await;
    let mut pool = TestPool {
        statuses: vec![
            KeyStatus::new(
                KeyId::new("k1"),
                KeyLifecycle::Active,
                0,
                UpstreamMeters::new(
                    Some(MeterSnapshot::new(MeterStatus::RateLimited, 100, 0, 10)),
                    None,
                    None,
                ),
            )
            .with_free_models_enabled(true),
        ],
        ..Default::default()
    };
    pool.models
        .insert(KeyId::new("k1"), vec![model("a"), model("free-a")]);
    pool.free_models
        .entry("p".to_owned())
        .or_default()
        .insert("free-a".to_owned());
    let view = alias_detail(&storage, &pool, &["p".to_owned()], "fast", 10)
        .await
        .expect("detail");
    assert_eq!(
        view.targets[0].availability,
        TargetAvailability::Unavailable,
        "the console pill must agree with proxy selection: a rate-limited key is not eligible for a paid model"
    );
    assert_eq!(
        view.targets[1].availability,
        TargetAvailability::Available,
        "a rate-limited key still serves a free model through the fallback policy"
    );
}

#[tokio::test]
async fn free_model_ids_do_not_cross_provider_boundary() {
    use ocp_kernel_keypool::{MeterSnapshot, MeterStatus, UpstreamMeters};

    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", "p").await;
    seed_key(&storage, "k2", "q").await;
    let alias = StoredAlias::new(
        "fast",
        vec![
            AliasTarget::new("p", "same-id", 50).unwrap(),
            AliasTarget::new("q", "same-id", 50).unwrap(),
        ],
        1,
        1,
    )
    .unwrap();
    seed_alias(&storage, &alias).await;
    let metered = |key| {
        KeyStatus::new(
            KeyId::new(key),
            KeyLifecycle::Active,
            0,
            UpstreamMeters::new(
                Some(MeterSnapshot::new(MeterStatus::RateLimited, 100, 0, 10)),
                None,
                None,
            ),
        )
        .with_free_models_enabled(true)
    };
    let mut pool = TestPool {
        statuses: vec![metered("k1"), metered("k2")],
        ..Default::default()
    };
    pool.models.insert(KeyId::new("k1"), vec![model("same-id")]);
    pool.models.insert(KeyId::new("k2"), vec![model("same-id")]);
    pool.free_models
        .entry("p".to_owned())
        .or_default()
        .insert("same-id".to_owned());

    let view = alias_detail(
        &storage,
        &pool,
        &["p".to_owned(), "q".to_owned()],
        "fast",
        10,
    )
    .await
    .expect("detail");
    assert_eq!(
        view.targets[0].availability,
        TargetAvailability::Available,
        "case=free in owning provider"
    );
    assert_eq!(
        view.targets[1].availability,
        TargetAvailability::Unavailable,
        "case=same id is not free in the other provider"
    );
}

#[tokio::test]
async fn stale_target_edit_conflicts_instead_of_overwriting() {
    use super::mutations::persist_targets;

    let storage = InMemoryStorage::new();
    let alias =
        StoredAlias::new("fast", vec![AliasTarget::new("p", "m", 1).unwrap()], 1, 2).unwrap();
    seed_alias(&storage, &alias).await;

    // One editor commits; a second still holds the version it read before.
    let stale = storage.find_alias("fast").await.unwrap().unwrap();
    edit_target(
        &storage,
        &admin(),
        "fast",
        "p",
        "m",
        |target| target.with_weight(9),
        "a1",
        10,
    )
    .await
    .expect("first editor wins");
    let result = persist_targets(
        &storage,
        &stale,
        vec![AliasTarget::new("p", "m", 5).unwrap()],
        "a2",
        &admin(),
        11,
    )
    .await;
    assert_eq!(
        result,
        Err(ConsoleError::Conflict),
        "the stale editor conflicts instead of overwriting"
    );
    let stored = storage.find_alias("fast").await.unwrap().unwrap();
    assert_eq!(stored.targets()[0].weight(), 9, "case=winner persists");
    assert_eq!(
        storage.list_alias_audit("fast").await.unwrap().len(),
        2,
        "case=seed plus winner audited, never the loser"
    );
}

#[tokio::test]
async fn shadowing_flags_catalog_and_provider_ids() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "k1", "p").await;
    let mut pool = TestPool {
        statuses: vec![status("k1", KeyLifecycle::Active)],
        ..Default::default()
    };
    pool.models.insert(KeyId::new("k1"), vec![model("gpt-4o")]);
    let providers = vec!["p".to_owned()];

    create_alias(&storage, &providers, &admin(), "gpt-4o", "a1", 10)
        .await
        .expect("catalog shadow is allowed with confirmation upstream");
    let view = aliases_view(&storage, &pool, &providers, 10)
        .await
        .expect("view");
    assert_eq!(view.rows[0].shadowed, vec!["gpt-4o".to_owned()]);

    // A provider id can never be created through the use case, but a stored
    // legacy row still renders as shadowing.
    let alias =
        StoredAlias::new("p", vec![AliasTarget::new("p", "gpt-4o", 1).unwrap()], 1, 1).unwrap();
    seed_alias(&storage, &alias).await;
    let view = aliases_view(&storage, &pool, &providers, 10)
        .await
        .expect("view");
    let row = view.rows.iter().find(|row| row.id == "p").unwrap();
    assert_eq!(row.shadowed, vec!["p".to_owned()]);
}
