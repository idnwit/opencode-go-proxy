//! Public alias view models rendered by the console web layer.

use ocp_storage_contract::AliasTarget;

/// Last-known runtime availability of one alias target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetAvailability {
    /// Provider registered, an eligible key exists, and a known catalog lists the model.
    Available,
    /// A known reason excludes the target.
    Unavailable,
    /// The proxy has not reported enough runtime data to decide.
    Unknown,
}

impl TargetAvailability {
    /// Short pill label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Unavailable => "unavailable",
            Self::Unknown => "—",
        }
    }
}

/// One rendered alias target row.
pub struct AliasTargetRow {
    /// Provider id.
    pub provider: String,
    /// Provider-native model id.
    pub model: String,
    /// Relative weight; zero drains.
    pub weight: u32,
    /// Whether the upstream route applies stop sequences; off means emulated.
    pub native_stop: bool,
    /// Effective share over last-known available targets; `None` for drain.
    pub effective_share: Option<u8>,
    /// Last-known availability.
    pub availability: TargetAvailability,
    /// Why the availability pill reads as it does.
    pub availability_note: &'static str,
    /// Partition-wide sticky sessions for the target's provider.
    pub pinned_sessions: Option<usize>,
}

/// One rendered alias list row.
pub struct AliasRow {
    /// Alias id.
    pub id: String,
    /// Target rows.
    pub targets: Vec<AliasTargetRow>,
    /// `N of M available` summary.
    pub availability_summary: String,
    /// Catalog or provider ids this alias overlaps.
    pub shadowed: Vec<String>,
    /// Partition-wide sticky sessions across the alias's providers.
    pub pinned_sessions: Option<usize>,
    /// Whether the alias has no targets yet.
    pub is_draft: bool,
    /// Whether the alias is enabled; disabled aliases never reach the proxy.
    pub enabled: bool,
}

/// The `/admin/aliases` view.
pub struct AdminAliasesView {
    /// One row per alias in id order.
    pub rows: Vec<AliasRow>,
    /// Alias count.
    pub alias_count: usize,
    /// Target count across aliases.
    pub target_count: usize,
    /// Aliases overlapping at least one catalog or provider id.
    pub shadowing_count: usize,
    /// Sticky sessions across every pool key, when reported.
    pub sticky_total: Option<usize>,
    /// Whether counts render last-known sync state.
    pub last_known: bool,
}

/// One provider's last-known catalog model ids for the add-target selects.
pub struct ProviderModels {
    /// Provider id.
    pub provider: String,
    /// Model ids in the last successful catalog, sorted.
    pub models: Vec<String>,
}

/// One audit entry rendered on the detail page.
pub struct AliasAuditRow {
    /// Mutation instant.
    pub at_unix: u64,
    /// Admin member id.
    pub admin_id: String,
    /// Targets before, formatted.
    pub old_targets: String,
    /// Targets after, formatted.
    pub new_targets: String,
}

/// The `/admin/aliases/{id}` view.
pub struct AdminAliasView {
    /// Alias id.
    pub id: String,
    /// Creation time.
    pub created_at_unix: u64,
    /// Last mutation time.
    pub updated_at_unix: u64,
    /// Target rows.
    pub targets: Vec<AliasTargetRow>,
    /// Provider catalogs available in the add-target form.
    pub providers: Vec<ProviderModels>,
    /// Shadowed catalog or provider ids.
    pub shadowed: Vec<String>,
    /// Partition-wide sticky sessions across the alias's providers.
    pub pinned_sessions: Option<usize>,
    /// Audit trail, newest first.
    pub audit: Vec<AliasAuditRow>,
    /// Whether runtime data is last-known sync state.
    pub last_known: bool,
    /// Whether the alias still has no targets.
    pub is_draft: bool,
    /// Whether the alias is enabled; disabled aliases never reach the proxy.
    pub enabled: bool,
}

/// Formats targets as `provider · model · weight` entries joined by commas,
/// marking targets whose stop sequences the proxy emulates.
pub fn format_targets(targets: &[AliasTarget]) -> String {
    if targets.is_empty() {
        return "none".to_owned();
    }
    targets
        .iter()
        .map(|target| {
            format!(
                "{} · {} · {}{}",
                target.provider(),
                target.model(),
                target.weight(),
                if target.native_stop() {
                    ""
                } else {
                    " · stop emulated"
                }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}
