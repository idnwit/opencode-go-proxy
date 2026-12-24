//! Model-alias persistence port, stored definition, and audit record.
//!
//! `docs/specs/console/08-model-aliases.md` owns validation: alias ids are
//! 1..=128 printable ASCII characters without whitespace or `/`, targets are
//! unique `(provider, model)` pairs with unsigned weights, at most 16 per
//! alias, and at least one positive weight. A stored alias may still be an
//! empty draft: the console creates the id first and edits targets on the
//! detail page, while the runtime [`AliasDefinition`] that syncs to the proxy
//! always carries at least one target.

use crate::StorageError;

/// Maximum targets one alias carries (`docs/specs/console/08-model-aliases.md`).
pub const MAX_ALIAS_TARGETS: usize = 16;

/// Maximum alias id length in bytes.
pub const MAX_ALIAS_ID_LEN: usize = 128;

fn printable_id_char(byte: u8) -> bool {
    byte.is_ascii_graphic()
}

fn valid_target_part(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(char::is_control)
}

/// One `(provider id, upstream model id)` target with its relative weight.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AliasTarget {
    provider: String,
    model: String,
    weight: u32,
    native_stop: bool,
}

impl AliasTarget {
    /// Creates one target. Provider and model ids are non-empty and carry no
    /// control characters; any other text (Unicode, spaces, separators) is
    /// allowed because provider and model ids are opaque. The weight is any
    /// unsigned 32-bit value.
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        weight: u32,
    ) -> Result<Self, StorageError> {
        let provider = provider.into();
        let model = model.into();
        if !valid_target_part(&provider) || !valid_target_part(&model) {
            return Err(StorageError::InvalidInput);
        }
        Ok(Self {
            provider,
            model,
            weight,
            native_stop: true,
        })
    }

    /// Returns the provider id.
    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// Returns the provider-native upstream model id.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Returns the relative integer weight; zero drains the target.
    pub fn weight(&self) -> u32 {
        self.weight
    }

    /// Returns the same target with a replaced weight.
    pub fn with_weight(&self, weight: u32) -> Self {
        Self {
            weight,
            ..self.clone()
        }
    }

    /// Returns whether the upstream route applies stop sequences itself; when
    /// off, the proxy emulates them. New targets start on.
    pub fn native_stop(&self) -> bool {
        self.native_stop
    }

    /// Returns the same target with a replaced native-stop flag.
    pub fn with_native_stop(&self, native_stop: bool) -> Self {
        Self {
            native_stop,
            ..self.clone()
        }
    }
}

fn validate_id(id: &str) -> Result<(), StorageError> {
    if id.is_empty()
        || id.len() > MAX_ALIAS_ID_LEN
        || id == "."
        || id == ".."
        || !id.bytes().all(printable_id_char)
        || id.contains('/')
    {
        return Err(StorageError::InvalidInput);
    }
    Ok(())
}

fn validate_targets(targets: &[AliasTarget]) -> Result<(), StorageError> {
    if targets.len() > MAX_ALIAS_TARGETS {
        return Err(StorageError::InvalidInput);
    }
    for (index, target) in targets.iter().enumerate() {
        if targets[..index]
            .iter()
            .any(|other| other.provider == target.provider && other.model == target.model)
        {
            return Err(StorageError::InvalidInput);
        }
    }
    if !targets.is_empty() && targets.iter().all(|target| target.weight == 0) {
        return Err(StorageError::InvalidInput);
    }
    Ok(())
}

/// A complete, servable alias: one id and 1..=N validated targets.
///
/// This is the runtime shape the proxy installs from pool sync; a stored
/// draft with no targets never becomes one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AliasDefinition {
    id: String,
    targets: Vec<AliasTarget>,
}

impl AliasDefinition {
    /// Creates a servable alias. Zero targets and all-zero weights are
    /// rejected: the definition must be able to select something.
    pub fn new(id: impl Into<String>, mut targets: Vec<AliasTarget>) -> Result<Self, StorageError> {
        let id = id.into();
        validate_id(&id)?;
        if targets.is_empty() {
            return Err(StorageError::InvalidInput);
        }
        validate_targets(&targets)?;
        targets.sort_by(|left, right| {
            left.provider
                .cmp(&right.provider)
                .then_with(|| left.model.cmp(&right.model))
        });
        Ok(Self { id, targets })
    }

    /// Returns the client-facing alias id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns targets in deterministic `(provider, model)` order.
    pub fn targets(&self) -> &[AliasTarget] {
        &self.targets
    }
}

/// One persisted alias row: the definition plus its timestamps.
///
/// Targets may be empty while the console is still editing a freshly created
/// alias; [`Self::definition`] is the servable projection. `enabled` defaults
/// to true; a disabled alias stays stored but never syncs to the proxy
/// (`docs/specs/core/10-model-aliases.md` Catalog).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredAlias {
    id: String,
    targets: Vec<AliasTarget>,
    enabled: bool,
    created_at_unix: u64,
    updated_at_unix: u64,
}

impl StoredAlias {
    /// Creates a stored alias. Ids, target bounds, uniqueness, and weights are
    /// validated; an empty target list is a draft and stays storable.
    pub fn new(
        id: impl Into<String>,
        mut targets: Vec<AliasTarget>,
        created_at_unix: u64,
        updated_at_unix: u64,
    ) -> Result<Self, StorageError> {
        let id = id.into();
        validate_id(&id)?;
        validate_targets(&targets)?;
        targets.sort_by(|left, right| {
            left.provider
                .cmp(&right.provider)
                .then_with(|| left.model.cmp(&right.model))
        });
        Ok(Self {
            id,
            targets,
            enabled: true,
            created_at_unix,
            updated_at_unix,
        })
    }

    /// Returns the alias id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the configured targets in deterministic order.
    pub fn targets(&self) -> &[AliasTarget] {
        &self.targets
    }

    /// Returns whether the alias is enabled; disabled aliases never sync.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Returns creation time in unix seconds.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }

    /// Returns the last mutation time in unix seconds.
    pub fn updated_at_unix(&self) -> u64 {
        self.updated_at_unix
    }

    /// Returns whether the alias is still an empty draft.
    pub fn is_draft(&self) -> bool {
        self.targets.is_empty()
    }

    /// Projects the servable definition, rejecting drafts.
    pub fn definition(&self) -> Result<AliasDefinition, StorageError> {
        AliasDefinition::new(self.id.clone(), self.targets.clone())
    }

    /// Returns a copy with replaced targets and the supplied mutation instant.
    /// The enabled flag carries over unchanged.
    pub fn with_targets(
        &self,
        targets: Vec<AliasTarget>,
        updated_at_unix: u64,
    ) -> Result<Self, StorageError> {
        let mut alias = Self::new(
            self.id.clone(),
            targets,
            self.created_at_unix,
            updated_at_unix,
        )?;
        alias.enabled = self.enabled;
        Ok(alias)
    }

    /// Returns a copy with the replaced enabled flag and mutation instant.
    pub fn with_enabled(&self, enabled: bool, updated_at_unix: u64) -> Result<Self, StorageError> {
        let mut alias = Self::new(
            self.id.clone(),
            self.targets.clone(),
            self.created_at_unix,
            updated_at_unix,
        )?;
        alias.enabled = enabled;
        Ok(alias)
    }
}

/// One audited alias mutation: who changed which alias from what to what.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AliasAuditEntry {
    id: String,
    alias_id: String,
    admin_id: String,
    old_targets: Vec<AliasTarget>,
    new_targets: Vec<AliasTarget>,
    at_unix: u64,
}

impl AliasAuditEntry {
    /// Creates one audit entry. The alias id follows alias-id rules; the
    /// admin id is the mutating member id.
    pub fn new(
        id: impl Into<String>,
        alias_id: impl Into<String>,
        admin_id: impl Into<String>,
        old_targets: Vec<AliasTarget>,
        new_targets: Vec<AliasTarget>,
        at_unix: u64,
    ) -> Result<Self, StorageError> {
        let alias_id = alias_id.into();
        validate_id(&alias_id)?;
        validate_targets(&old_targets)?;
        validate_targets(&new_targets)?;
        let admin_id = admin_id.into();
        if admin_id.is_empty() {
            return Err(StorageError::InvalidInput);
        }
        Ok(Self {
            id: id.into(),
            alias_id,
            admin_id,
            old_targets,
            new_targets,
            at_unix,
        })
    }

    /// Returns the opaque audit entry id.
    pub fn id(&self) -> &str {
        &self.id
    }
    /// Returns the mutated alias id.
    pub fn alias_id(&self) -> &str {
        &self.alias_id
    }
    /// Returns the admin member id that performed the mutation.
    pub fn admin_id(&self) -> &str {
        &self.admin_id
    }
    /// Returns the target set before the mutation.
    pub fn old_targets(&self) -> &[AliasTarget] {
        &self.old_targets
    }
    /// Returns the target set after the mutation.
    pub fn new_targets(&self) -> &[AliasTarget] {
        &self.new_targets
    }
    /// Returns the mutation instant in unix seconds.
    pub fn at_unix(&self) -> u64 {
        self.at_unix
    }
}

/// One alias mutation applied together with its audit entry.
///
/// The variants carry the version the editor read, so a concurrent mutation
/// between read and write fails closed instead of silently overwriting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AliasChange {
    /// Insert a new alias; an existing id conflicts, never overwrites.
    Create(StoredAlias),
    /// Replace the targets of the version the editor read.
    Update {
        /// The new alias row; its `updated_at_unix` is the new version.
        alias: StoredAlias,
        /// The version the editor based its change on.
        expected_updated_at_unix: u64,
    },
    /// Delete the version the editor read.
    Delete {
        /// Alias id.
        id: String,
        /// The version the editor based its change on.
        expected_updated_at_unix: u64,
    },
}

impl AliasChange {
    /// Returns the alias id this change applies to.
    pub fn alias_id(&self) -> &str {
        match self {
            Self::Create(alias) => alias.id(),
            Self::Update { alias, .. } => alias.id(),
            Self::Delete { id, .. } => id,
        }
    }

    /// Validates that the audit entry describes exactly this change against
    /// the current row inside the transaction.
    pub fn check_audit(
        &self,
        current: Option<&StoredAlias>,
        audit: &AliasAuditEntry,
    ) -> Result<(), StorageError> {
        if audit.alias_id() != self.alias_id() {
            return Err(StorageError::InvalidInput);
        }
        let (old, new): (Vec<AliasTarget>, Vec<AliasTarget>) = match self {
            Self::Create(alias) => (Vec::new(), alias.targets().to_vec()),
            Self::Update {
                alias,
                expected_updated_at_unix,
            } => {
                if alias.updated_at_unix() <= *expected_updated_at_unix {
                    return Err(StorageError::InvalidInput);
                }
                (
                    current.ok_or(StorageError::NotFound)?.targets().to_vec(),
                    alias.targets().to_vec(),
                )
            }
            Self::Delete { .. } => (
                current.ok_or(StorageError::NotFound)?.targets().to_vec(),
                Vec::new(),
            ),
        };
        if audit.old_targets() != old.as_slice() || audit.new_targets() != new.as_slice() {
            return Err(StorageError::InvalidInput);
        }
        Ok(())
    }
}

/// Alias persistence port: definitions plus their audit trail.
pub trait AliasStore {
    /// Lists aliases in deterministic id order.
    fn list_aliases(&self) -> impl Future<Output = Result<Vec<StoredAlias>, StorageError>> + Send;
    /// Reads one alias by id.
    fn find_alias(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Option<StoredAlias>, StorageError>> + Send;
    /// Applies one mutation and appends its audit entry atomically.
    ///
    /// `Create` is insert-only: an existing id fails with
    /// [`StorageError::Conflict`] and never overwrites. `Update` and `Delete`
    /// compare the stored `updated_at_unix` with the expected version:
    /// mismatch fails with [`StorageError::Conflict`], an absent row with
    /// [`StorageError::NotFound`]. Either both the mutation and the audit
    /// entry apply, or neither does.
    fn apply_alias_change(
        &self,
        change: AliasChange,
        audit: AliasAuditEntry,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Lists one alias's audit entries newest first.
    fn list_alias_audit(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Vec<AliasAuditEntry>, StorageError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(provider: &str, model: &str, weight: u32) -> AliasTarget {
        AliasTarget::new(provider, model, weight).expect("valid target")
    }

    #[test]
    fn id_rules_reject_empty_long_slash_space_dot_and_control() {
        let cases = [
            ("", false),
            ("ok-id", true),
            ("has space", false),
            (" fast ", false),
            ("has/slash", false),
            (".", false),
            ("..", false),
            (".hidden", true),
            ("tab\tid", false),
            ("ünïcode", false),
        ];
        for (id, ok) in cases {
            let result = AliasDefinition::new(id, vec![target("p", "m", 1)]);
            assert_eq!(result.is_ok(), ok, "case=id-{id:?}");
        }
        let long = "a".repeat(MAX_ALIAS_ID_LEN + 1);
        assert!(AliasDefinition::new(long, vec![target("p", "m", 1)]).is_err());
    }

    #[test]
    fn target_rules_reject_empty_duplicates_over_limit_and_all_zero() {
        assert!(
            AliasDefinition::new("a", vec![]).is_err(),
            "case=zero-targets"
        );
        assert!(
            AliasDefinition::new("a", vec![target("p", "m", 0), target("p", "m", 5)]).is_err(),
            "case=duplicate-pair"
        );
        assert!(
            AliasDefinition::new("a", vec![target("p", "m", 0), target("q", "n", 0)]).is_err(),
            "case=all-zero"
        );
        let many: Vec<AliasTarget> = (0..=MAX_ALIAS_TARGETS)
            .map(|index| target("p", &format!("m{index}"), 1))
            .collect();
        assert!(AliasDefinition::new("a", many).is_err(), "case=over-limit");
        assert!(AliasTarget::new("", "m", 1).is_err(), "case=empty-provider");
        assert!(AliasTarget::new("p", "", 1).is_err(), "case=empty-model");
        assert!(
            AliasTarget::new("provider with space", "model/with/slash ünïcode", 1).is_ok(),
            "case=non-ascii and separators allowed"
        );
        assert!(
            AliasTarget::new("p", "bad\u{7}model", 1).is_err(),
            "case=control rejected"
        );
    }

    #[test]
    fn stored_alias_allows_draft_but_definition_rejects_it() {
        let draft = StoredAlias::new("draft", vec![], 10, 10).expect("draft stores");
        assert!(draft.is_draft());
        assert!(draft.definition().is_err(), "case=draft-not-servable");
        let filled = draft
            .with_targets(vec![target("p", "m", 0), target("q", "n", 3)], 20)
            .expect("valid targets");
        assert_eq!(filled.updated_at_unix(), 20);
        assert_eq!(filled.definition().expect("servable").targets().len(), 2);
    }

    #[test]
    fn enabled_defaults_true_and_survives_target_edits() {
        let alias = StoredAlias::new("a", vec![target("p", "m", 1)], 10, 10).expect("alias");
        assert!(alias.enabled(), "case=default-enabled");
        let disabled = alias.with_enabled(false, 20).expect("disable");
        assert!(!disabled.enabled(), "case=disabled");
        assert_eq!(disabled.created_at_unix(), 10, "case=created-preserved");
        assert_eq!(disabled.updated_at_unix(), 20, "case=version-advanced");
        assert_eq!(disabled.targets(), alias.targets(), "case=targets-kept");
        let retargeted = disabled
            .with_targets(vec![target("q", "n", 2)], 30)
            .expect("retarget");
        assert!(!retargeted.enabled(), "case=flag-survives-target-edit");
        assert!(alias.enabled(), "case=original-unchanged");
    }

    #[test]
    fn update_change_requires_a_newer_version() {
        let current = StoredAlias::new("a", vec![target("p", "m", 1)], 10, 10).expect("current");
        let same_version = current
            .with_targets(vec![target("p", "m", 2)], 10)
            .expect("same version");
        let audit = AliasAuditEntry::new(
            "au",
            "a",
            "admin",
            current.targets().to_vec(),
            same_version.targets().to_vec(),
            10,
        )
        .expect("audit");
        let change = AliasChange::Update {
            alias: same_version,
            expected_updated_at_unix: 10,
        };
        assert_eq!(
            change.check_audit(Some(&current), &audit),
            Err(super::StorageError::InvalidInput),
            "case=version must advance"
        );
    }

    #[test]
    fn targets_normalize_to_deterministic_order() {
        let alias = AliasDefinition::new(
            "a",
            vec![
                target("z", "m", 1),
                target("a", "n", 2),
                target("a", "m", 3),
            ],
        )
        .expect("valid");
        let pairs: Vec<(&str, &str)> = alias
            .targets()
            .iter()
            .map(|target| (target.provider(), target.model()))
            .collect();
        assert_eq!(pairs, vec![("a", "m"), ("a", "n"), ("z", "m")]);
    }
}
