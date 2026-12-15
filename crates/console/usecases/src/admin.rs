//! Admin view assemblies: fleet usage, member drill-down, team editing.
//!
//! `docs/specs/console/04-usage-views.md` admin rules: fleet dashboard
//! aggregated across members with a per-member ranked table, per-member
//! drill-down with policy editing, and team views per `05-teams.md`.

use ocp_kernel_accounts::{Team, TeamId, TeamMembership, UserId};
use ocp_kernel_quota::{Dimension, QuotaPolicy, UsageTotals, VirtualQuota};
use ocp_storage_contract::{AccountStore, QuotaStore, UsageGroup, UsageQuery, UsageStore};

use crate::quota_view::{DimensionProgress, build_usage_totals, compose_virtual_quota};
use crate::{ConsoleError, ModelRow, Totals};

/// One per-member ranked fleet row.
#[derive(Clone)]
pub struct FleetMemberRow {
    /// Internal member id; fleet rows rank by usage before member records
    /// exist for them, so this row stays keyed on the opaque id.
    pub user_id: String,
    /// Total tokens in the window.
    pub tokens: u64,
    /// Requests in the window.
    pub requests: u64,
    /// Cost estimate in micro-USD.
    pub cost_micro_usd: u64,
    /// Share of fleet tokens in percent.
    pub share_percent: u8,
}

/// Admin fleet usage view data.
pub struct AdminFleetView {
    /// Fleet headline stats.
    pub totals: Totals,
    /// Per-member rows ranked by tokens.
    pub members: Vec<FleetMemberRow>,
    /// Per-model rows ranked by tokens.
    pub models: Vec<ModelRow>,
}

/// Admin member drill-down view data.
pub struct AdminMemberView {
    /// The member id under inspection.
    pub user_id: UserId,
    /// Display name when the member is provisioned.
    pub display_name: String,
    /// Verified email when provisioned.
    pub email: String,
    /// Private policy when set.
    pub private_policy: Option<QuotaPolicy>,
    /// Composed virtual quota.
    pub quota: VirtualQuota,
    /// Month usage totals.
    pub usage: UsageTotals,
    /// Total-tokens progress.
    pub total: DimensionProgress,
    /// Quota sources with labels.
    pub sources: Vec<(String, QuotaPolicy)>,
}

/// Assembles the fleet view for one window.
pub(crate) async fn fleet<S>(
    storage: &S,
    from_ms: u64,
    to_ms: u64,
) -> Result<AdminFleetView, ConsoleError>
where
    S: UsageStore,
{
    let by_user = UsageQuery::new(None, from_ms, to_ms, UsageGroup::User)
        .map_err(|_| ConsoleError::Backend)?;
    let user_rows = storage
        .query_usage(&by_user)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let by_model = UsageQuery::new(None, from_ms, to_ms, UsageGroup::Model)
        .map_err(|_| ConsoleError::Backend)?;
    let model_rows = storage
        .query_usage(&by_model)
        .await
        .map_err(|_| ConsoleError::Backend)?;

    let mut totals = Totals::default();
    let fleet_tokens: u64 = user_rows
        .iter()
        .map(|row| row.input_tokens() + row.output_tokens() + row.cache_read_tokens())
        .sum();
    for row in &user_rows {
        totals.requests = totals.requests.saturating_add(row.requests());
        totals.input_tokens = totals.input_tokens.saturating_add(row.input_tokens());
        totals.output_tokens = totals.output_tokens.saturating_add(row.output_tokens());
        totals.cost_micro_usd = totals.cost_micro_usd.saturating_add(row.cost_micro_usd());
    }
    let mut members: Vec<FleetMemberRow> = user_rows
        .iter()
        .map(|row| {
            let tokens = row.input_tokens() + row.output_tokens() + row.cache_read_tokens();
            FleetMemberRow {
                user_id: row.group().to_owned(),
                tokens,
                requests: row.requests(),
                cost_micro_usd: row.cost_micro_usd(),
                share_percent: if fleet_tokens == 0 {
                    0
                } else {
                    u8::try_from((tokens.saturating_mul(100) / fleet_tokens).min(100))
                        .unwrap_or(100)
                },
            }
        })
        .collect();
    members.sort_by(|a, b| b.tokens.cmp(&a.tokens));

    let total_model_tokens: u64 = model_rows
        .iter()
        .map(|row| row.input_tokens() + row.output_tokens() + row.cache_read_tokens())
        .sum();
    let mut models: Vec<ModelRow> = model_rows
        .iter()
        .map(|row| {
            let tokens = row.input_tokens() + row.output_tokens() + row.cache_read_tokens();
            ModelRow {
                model: row.group().to_owned(),
                requests: row.requests(),
                tokens,
                cost_micro_usd: row.cost_micro_usd(),
                share_percent: if total_model_tokens == 0 {
                    0
                } else {
                    u8::try_from((tokens.saturating_mul(100) / total_model_tokens).min(100))
                        .unwrap_or(100)
                },
            }
        })
        .collect();
    models.sort_by(|a, b| b.tokens.cmp(&a.tokens));

    Ok(AdminFleetView {
        totals,
        members,
        models,
    })
}

/// Assembles the admin drill-down for one member.
pub(crate) async fn member_detail<S>(
    storage: &S,
    user: &UserId,
    now_unix: u64,
) -> Result<AdminMemberView, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore,
{
    let month = ocp_kernel_quota::QuotaPeriod::containing(now_unix);
    let query = UsageQuery::new(
        Some(user.clone()),
        month.starts_at_unix() * 1_000,
        month.resets_at_unix() * 1_000,
        UsageGroup::Model,
    )
    .map_err(|_| ConsoleError::Backend)?;
    let rows = storage
        .query_usage(&query)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let usage = build_usage_totals(&rows);
    let private_policy = storage
        .private_policy(user)
        .await
        .map_err(|_| ConsoleError::Backend)?
        .map(|policy| crate::quota_view::clone_policy(&policy));
    let (quota, labeled) = compose_virtual_quota(storage, user)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let total = DimensionProgress::derive(&quota, &usage, &Dimension::TokensTotal);
    let sources = labeled
        .into_iter()
        .map(|(label, policy)| (label, crate::quota_view::clone_policy(&policy)))
        .collect();
    let member = storage
        .find_member(user)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    Ok(AdminMemberView {
        user_id: user.clone(),
        display_name: member
            .as_ref()
            .map(|m| m.display_name().to_owned())
            .unwrap_or_else(|| user.as_str().to_owned()),
        email: member
            .as_ref()
            .map(|m| m.email().to_owned())
            .unwrap_or_default(),
        private_policy,
        quota,
        usage,
        total,
        sources,
    })
}

/// Creates a team with a generated id.
pub(crate) async fn create_team<S>(
    storage: &S,
    name: String,
    policy: QuotaPolicy,
    randomness: &(dyn Fn() -> [u8; 32] + Send + Sync),
    now_unix: u64,
) -> Result<TeamId, ConsoleError>
where
    S: QuotaStore,
{
    let id = TeamId::new(crate::tokens::opaque_id("team_", &randomness()));
    let team =
        Team::new(id.clone(), name, policy, now_unix).map_err(|_| ConsoleError::InvalidInput)?;
    storage
        .upsert_team(&team)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    Ok(id)
}

/// Adds one bare membership; the team allocation counts at once.
///
/// `docs/specs/console/05-teams.md` lifecycle: allocation counts toward the
/// member's effective limit immediately because composition reads live sources.
pub(crate) async fn add_team_member<S>(
    storage: &S,
    team: &TeamId,
    user: &UserId,
    now_unix: u64,
) -> Result<(), ConsoleError>
where
    S: QuotaStore,
{
    let membership = TeamMembership::new(team.clone(), user.clone(), now_unix);
    storage
        .upsert_membership(&membership)
        .await
        .map_err(|_| ConsoleError::Backend)
}

/// Removes one membership; allocation stops counting immediately.
pub(crate) async fn remove_team_member<S>(
    storage: &S,
    team: &TeamId,
    user: &UserId,
) -> Result<(), ConsoleError>
where
    S: QuotaStore,
{
    storage
        .remove_membership(team, user)
        .await
        .map_err(|error| match error {
            ocp_storage_contract::StorageError::NotFound => ConsoleError::NotFound,
            _ => ConsoleError::Backend,
        })
}

/// One row of the admin members list.
pub struct AdminMemberRow {
    /// Member id.
    pub user_id: UserId,
    /// Display name.
    pub display_name: String,
    /// Verified email.
    pub email: String,
    /// Console role.
    pub role: ocp_kernel_accounts::Role,
    /// Private policy summary when present.
    pub private_policy: Option<QuotaPolicy>,
    /// Team names the member belongs to.
    pub teams: Vec<String>,
    /// Month tokens used.
    pub month_tokens: u64,
    /// Effective total-tokens progress.
    pub progress: DimensionProgress,
}

/// Assembles the admin members list with quota composition per member.
///
/// Per-member composition is N+1 by construction; the in-memory bootstrap
/// adapter makes each read trivial, and the durable adapter contract review
/// is the place to batch this if it ever matters.
pub(crate) async fn members_list<S>(
    storage: &S,
    now_unix: u64,
) -> Result<Vec<AdminMemberRow>, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore,
{
    let month = ocp_kernel_quota::QuotaPeriod::containing(now_unix);
    let mut rows = Vec::new();
    let members = storage
        .list_members()
        .await
        .map_err(|_| ConsoleError::Backend)?;
    for member in &members {
        let user = member.id();
        let query = UsageQuery::new(
            Some(user.clone()),
            month.starts_at_unix() * 1_000,
            month.resets_at_unix() * 1_000,
            UsageGroup::Model,
        )
        .map_err(|_| ConsoleError::Backend)?;
        let usage_rows = storage
            .query_usage(&query)
            .await
            .map_err(|_| ConsoleError::Backend)?;
        let usage = build_usage_totals(&usage_rows);
        let month_tokens = usage.get(&Dimension::TokensTotal);
        let (quota, labeled) = compose_virtual_quota(storage, user)
            .await
            .map_err(|_| ConsoleError::Backend)?;
        let progress = DimensionProgress::derive(&quota, &usage, &Dimension::TokensTotal);
        let private_policy = storage
            .private_policy(user)
            .await
            .map_err(|_| ConsoleError::Backend)?
            .map(|policy| crate::quota_view::clone_policy(&policy));
        rows.push(AdminMemberRow {
            user_id: user.clone(),
            display_name: member.display_name().to_owned(),
            email: member.email().to_owned(),
            role: member.role(),
            private_policy,
            teams: labeled
                .iter()
                .filter(|(label, _)| label != "private")
                .map(|(label, _)| label.clone())
                .collect(),
            month_tokens,
            progress,
        });
    }
    rows.sort_by(|a, b| a.user_id.cmp(&b.user_id));
    Ok(rows)
}

/// One row of the admin teams list.
pub struct AdminTeamRow {
    /// Team id.
    pub team_id: TeamId,
    /// Team name.
    pub name: String,
    /// Member count.
    pub member_count: usize,
    /// Per-member allocation policy.
    pub policy: QuotaPolicy,
    /// Sum of current members' month tokens — informational only.
    pub month_burn_tokens: u64,
}

/// Assembles the admin teams list.
pub(crate) async fn teams_list<S>(
    storage: &S,
    now_unix: u64,
) -> Result<Vec<AdminTeamRow>, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore,
{
    let month = ocp_kernel_quota::QuotaPeriod::containing(now_unix);
    let teams = storage
        .list_teams()
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let mut rows = Vec::new();
    for team in &teams {
        let memberships = storage
            .memberships_for_team(team.id())
            .await
            .map_err(|_| ConsoleError::Backend)?;
        let mut burn = 0u64;
        for membership in &memberships {
            let query = UsageQuery::new(
                Some(membership.user_id().clone()),
                month.starts_at_unix() * 1_000,
                month.resets_at_unix() * 1_000,
                UsageGroup::Model,
            )
            .map_err(|_| ConsoleError::Backend)?;
            for row in storage
                .query_usage(&query)
                .await
                .map_err(|_| ConsoleError::Backend)?
            {
                burn = burn.saturating_add(
                    row.input_tokens() + row.output_tokens() + row.cache_read_tokens(),
                );
            }
        }
        rows.push(AdminTeamRow {
            team_id: team.id().clone(),
            name: team.name().to_owned(),
            member_count: memberships.len(),
            policy: crate::quota_view::clone_policy(team.policy()),
            month_burn_tokens: burn,
        });
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(rows)
}

/// One member row of the team detail view.
pub struct TeamMemberRow {
    /// Member id.
    pub user_id: UserId,
    /// Display name.
    pub display_name: String,
    /// Verified email.
    pub email: String,
    /// Month tokens used by this member.
    pub month_tokens: u64,
}

/// Admin team detail view data.
pub struct AdminTeamView {
    /// Team id.
    pub team_id: TeamId,
    /// Team name.
    pub name: String,
    /// Per-member allocation policy.
    pub policy: QuotaPolicy,
    /// Member rows in deterministic order.
    pub members: Vec<TeamMemberRow>,
}

/// Assembles the admin team detail.
pub(crate) async fn team_detail<S>(
    storage: &S,
    team: &TeamId,
    now_unix: u64,
) -> Result<Option<AdminTeamView>, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore,
{
    let month = ocp_kernel_quota::QuotaPeriod::containing(now_unix);
    let Some(team) = storage
        .find_team(team)
        .await
        .map_err(|_| ConsoleError::Backend)?
    else {
        return Ok(None);
    };
    let memberships = storage
        .memberships_for_team(team.id())
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let mut members = Vec::new();
    for membership in &memberships {
        let query = UsageQuery::new(
            Some(membership.user_id().clone()),
            month.starts_at_unix() * 1_000,
            month.resets_at_unix() * 1_000,
            UsageGroup::Model,
        )
        .map_err(|_| ConsoleError::Backend)?;
        let mut tokens = 0u64;
        for row in storage
            .query_usage(&query)
            .await
            .map_err(|_| ConsoleError::Backend)?
        {
            tokens = tokens
                .saturating_add(row.input_tokens() + row.output_tokens() + row.cache_read_tokens());
        }
        let member = storage
            .find_member(membership.user_id())
            .await
            .map_err(|_| ConsoleError::Backend)?;
        members.push(TeamMemberRow {
            user_id: membership.user_id().clone(),
            display_name: member
                .as_ref()
                .map(|m| m.display_name().to_owned())
                .unwrap_or_else(|| membership.user_id().as_str().to_owned()),
            email: member
                .as_ref()
                .map(|m| m.email().to_owned())
                .unwrap_or_default(),
            month_tokens: tokens,
        });
    }
    Ok(Some(AdminTeamView {
        team_id: team.id().clone(),
        name: team.name().to_owned(),
        policy: crate::quota_view::clone_policy(team.policy()),
        members,
    }))
}
