//! AliasStore contract tests: definitions and their audit trail.

mod util;

use ocp_storage_contract::{
    AliasAuditEntry, AliasChange, AliasStore, AliasTarget, StorageError, StoredAlias,
};
use ocp_storage_inmem::InMemoryStorage;
use util::block_on;

fn alias(id: &str, weight: u32) -> StoredAlias {
    StoredAlias::new(
        id,
        vec![AliasTarget::new("p", "m", weight).expect("target")],
        10,
        10,
    )
    .expect("alias")
}

fn audit(
    id: &str,
    alias_id: &str,
    old: &[AliasTarget],
    new: &[AliasTarget],
    at: u64,
) -> AliasAuditEntry {
    AliasAuditEntry::new(id, alias_id, "admin-1", old.to_vec(), new.to_vec(), at).expect("audit")
}

#[test]
fn alias_crud_and_audit_roundtrip() {
    block_on(async {
        let storage = InMemoryStorage::new();
        assert!(storage.list_aliases().await.unwrap().is_empty());
        let b = alias("b", 1);
        storage
            .apply_alias_change(
                AliasChange::Create(b.clone()),
                audit("au-b", "b", &[], b.targets(), 10),
            )
            .await
            .expect("b");
        let a = alias("a", 2);
        storage
            .apply_alias_change(
                AliasChange::Create(a.clone()),
                audit("au-a", "a", &[], a.targets(), 10),
            )
            .await
            .expect("a");
        let listed = storage.list_aliases().await.unwrap();
        let ids: Vec<&str> = listed.iter().map(StoredAlias::id).collect();
        assert_eq!(ids, vec!["a", "b"], "case=deterministic-order");

        let audit_rows = storage.list_alias_audit("a").await.unwrap();
        assert_eq!(audit_rows.len(), 1, "case=audit-stored");
        assert_eq!(audit_rows[0].admin_id(), "admin-1");

        storage
            .apply_alias_change(
                AliasChange::Delete {
                    id: "a".to_owned(),
                    expected_updated_at_unix: 10,
                },
                audit("au-del", "a", listed[0].targets(), &[], 20),
            )
            .await
            .expect("delete");
        assert!(storage.find_alias("a").await.unwrap().is_none());
    });
}

#[test]
fn conflicting_changes_apply_neither_mutation_nor_audit() {
    block_on(async {
        let storage = InMemoryStorage::new();
        let original = alias("a", 1);
        storage
            .apply_alias_change(
                AliasChange::Create(original.clone()),
                audit("au-create", "a", &[], original.targets(), 10),
            )
            .await
            .expect("create");

        // Insert-only create never overwrites.
        assert_eq!(
            storage
                .apply_alias_change(
                    AliasChange::Create(alias("a", 9)),
                    audit("au-dup", "a", &[], alias("a", 9).targets(), 11),
                )
                .await,
            Err(StorageError::Conflict),
            "case=create-conflict"
        );

        // Stale version conflicts and writes no audit.
        let changed = original
            .with_targets(vec![AliasTarget::new("p", "m", 5).unwrap()], 12)
            .unwrap();
        assert_eq!(
            storage
                .apply_alias_change(
                    AliasChange::Update {
                        alias: changed.clone(),
                        expected_updated_at_unix: 99,
                    },
                    audit("au-stale", "a", original.targets(), changed.targets(), 12),
                )
                .await,
            Err(StorageError::Conflict),
            "case=cas-conflict"
        );
        let current = storage.find_alias("a").await.unwrap().unwrap();
        assert_eq!(current.targets()[0].weight(), 1, "case=unchanged");
        assert_eq!(
            storage.list_alias_audit("a").await.unwrap().len(),
            1,
            "case=no-orphan-audit"
        );

        // Audit that does not describe the change is rejected atomically.
        assert_eq!(
            storage
                .apply_alias_change(
                    AliasChange::Update {
                        alias: changed,
                        expected_updated_at_unix: 10,
                    },
                    audit("au-wrong", "a", original.targets(), &[], 12),
                )
                .await,
            Err(StorageError::InvalidInput),
            "case=audit-mismatch"
        );
        assert_eq!(
            storage.find_alias("a").await.unwrap().unwrap().targets()[0].weight(),
            1
        );
        assert_eq!(storage.list_alias_audit("a").await.unwrap().len(), 1);

        // Reusing an audit id conflicts atomically before any mutation.
        let next = original
            .with_targets(vec![AliasTarget::new("p", "m", 7).unwrap()], 13)
            .unwrap();
        assert_eq!(
            storage
                .apply_alias_change(
                    AliasChange::Update {
                        alias: next.clone(),
                        expected_updated_at_unix: 10,
                    },
                    audit("au-create", "a", original.targets(), next.targets(), 13),
                )
                .await,
            Err(StorageError::Conflict),
            "case=audit-id-unique"
        );
        assert_eq!(
            storage.find_alias("a").await.unwrap().unwrap().targets()[0].weight(),
            1,
            "case=duplicate-audit-mutates-nothing"
        );
    });
}
