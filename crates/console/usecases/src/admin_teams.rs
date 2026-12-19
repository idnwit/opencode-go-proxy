//! Team editing assemblies: creation, membership lifecycle, team views.
//!
//! `docs/specs/console/05-teams.md`: team names are unique, memberships are
//! bare, and every member is individually allocated the team's policy.

use std::collections::BTreeSet;

use ocp_kernel_accounts::{Team, TeamId, TeamMembership, UserId};
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{AccountStore, QuotaStore, UsageGroup, UsageQuery, UsageStore};

use crate::ConsoleError;

/// Creates a team with a generated id.
///
/// `docs/specs/console/05-teams.md` model rule 3: team names are unique, so
/// creation conflicts when another team already carries the name.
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
    let name = name.trim().to_owned();
    let teams = storage
        .list_teams()
        .await
        .map_err(|_| ConsoleError::Backend)?;
    if teams.iter().any(|team| team.name() == name) {
        return Err(ConsoleError::Conflict);
    }
    let id = TeamId::new(crate::tokens::opaque_id("team_", &randomness()));
    let team =
        Team::new(id.clone(), name, policy, now_unix).map_err(|_| ConsoleError::InvalidInput)?;
    storage
        .upsert_team(&team)
        .await
        .map_err(|error| match error {
            ocp_storage_contract::StorageError::Conflict => ConsoleError::Conflict,
            _ => ConsoleError::Backend,
        })?;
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
    S: QuotaStore + AccountStore,
{
    // Memberships must reference real entities: a typo'd user id otherwise
    // creates a phantom allocation row no member ever matches.
    if storage
        .find_team(team)
        .await
        .map_err(|_| ConsoleError::Backend)?
        .is_none()
    {
        return Err(ConsoleError::NotFound);
    }
    if storage
        .find_member(user)
        .await
        .map_err(|_| ConsoleError::Backend)?
        .is_none()
    {
        return Err(ConsoleError::NotFound);
    }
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

/// Updates a team's name and per-member allocation policy; admin only.
///
/// `docs/specs/console/05-teams.md`: editing the policy moves every member
/// together; names stay unique through the storage upsert. The team's id and
/// creation time are preserved.
pub(crate) async fn update_team<S>(
    storage: &S,
    team_id: &TeamId,
    name: String,
    policy: QuotaPolicy,
) -> Result<(), ConsoleError>
where
    S: QuotaStore,
{
    let existing = storage
        .find_team(team_id)
        .await
        .map_err(|_| ConsoleError::Backend)?
        .ok_or(ConsoleError::NotFound)?;
    let name = name.trim().to_owned();
    let team = Team::new(team_id.clone(), name, policy, existing.created_at_unix())
        .map_err(|_| ConsoleError::InvalidInput)?;
    storage
        .upsert_team(&team)
        .await
        .map_err(|error| match error {
            ocp_storage_contract::StorageError::Conflict => ConsoleError::Conflict,
            _ => ConsoleError::Backend,
        })
}

/// Deletes a team and cascades memberships; admin only.
pub(crate) async fn delete_team<S>(storage: &S, team_id: &TeamId) -> Result<(), ConsoleError>
where
    S: QuotaStore,
{
    storage
        .delete_team(team_id)
        .await
        .map_err(|error| match error {
            ocp_storage_contract::StorageError::NotFound => ConsoleError::NotFound,
            _ => ConsoleError::Backend,
        })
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
    /// Sum of current members' month estimated cost — informational only.
    pub month_burn_cost_micro_usd: u64,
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
        let mut burn_cost = 0u64;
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
                burn_cost = burn_cost.saturating_add(row.cost_micro_usd());
            }
        }
        rows.push(AdminTeamRow {
            team_id: team.id().clone(),
            name: team.name().to_owned(),
            member_count: memberships.len(),
            policy: crate::quota_view::clone_policy(team.policy()),
            month_burn_tokens: burn,
            month_burn_cost_micro_usd: burn_cost,
        });
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(rows)
}

/// One member row of the team detail view.
#[derive(Clone)]
pub struct TeamMemberRow {
    /// Member id.
    pub user_id: UserId,
    /// Display name.
    pub display_name: String,
    /// Verified email.
    pub email: String,
    /// Month tokens used by this member.
    pub month_tokens: u64,
    /// Month estimated cost used by this member in micro-USD.
    pub month_cost_micro_usd: u64,
}

/// One roster candidate available for adding to a team.
#[derive(Clone)]
pub struct TeamCandidateRow {
    /// Member id used only as the form value.
    pub user_id: UserId,
    /// Display name shown to the operator.
    pub display_name: String,
    /// Verified email shown to distinguish people.
    pub email: String,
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
    /// Members not yet in this team, sorted by display name then email.
    pub available_members: Vec<TeamCandidateRow>,
    /// Unified-anatomy usage sections, derived at query time over the
    /// members current at read time (`04-usage-views.md` rule 3).
    pub usage: crate::team_usage::TeamUsage,
}

/// Assembles the admin team detail.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn team_detail<S>(
    storage: &S,
    live_requests: &dyn crate::live_requests::LiveRequestLog,
    team: &TeamId,
    period: crate::period::Period,
    model_filter: Option<String>,
    now_unix: u64,
) -> Result<Option<AdminTeamView>, ConsoleError>
where
    S: AccountStore + UsageStore + QuotaStore + ocp_storage_contract::TimeSeriesStore,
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
    let existing_ids: BTreeSet<String> = memberships
        .iter()
        .map(|membership| membership.user_id().as_str().to_owned())
        .collect();
    for membership in &memberships {
        let query = UsageQuery::new(
            Some(membership.user_id().clone()),
            month.starts_at_unix() * 1_000,
            month.resets_at_unix() * 1_000,
            UsageGroup::Model,
        )
        .map_err(|_| ConsoleError::Backend)?;
        let mut tokens = 0u64;
        let mut cost = 0u64;
        for row in storage
            .query_usage(&query)
            .await
            .map_err(|_| ConsoleError::Backend)?
        {
            tokens = tokens
                .saturating_add(row.input_tokens() + row.output_tokens() + row.cache_read_tokens());
            cost = cost.saturating_add(row.cost_micro_usd());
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
            month_cost_micro_usd: cost,
        });
    }
    let mut available_members: Vec<TeamCandidateRow> = storage
        .list_members()
        .await
        .map_err(|_| ConsoleError::Backend)?
        .into_iter()
        .filter(|member| !existing_ids.contains(member.id().as_str()))
        .filter(|member| member.enabled())
        .map(|member| TeamCandidateRow {
            user_id: member.id().clone(),
            display_name: member.display_name().to_owned(),
            email: member.email().to_owned(),
        })
        .collect();
    available_members.sort_by(|left, right| {
        left.display_name
            .to_lowercase()
            .cmp(&right.display_name.to_lowercase())
            .then_with(|| left.email.cmp(&right.email))
            .then_with(|| left.user_id.cmp(&right.user_id))
    });
    let policy = crate::quota_view::clone_policy(team.policy());
    let member_ids: Vec<UserId> = members.iter().map(|row| row.user_id.clone()).collect();
    let burns: Vec<crate::team_usage::MemberBurn> = members
        .iter()
        .map(|row| crate::team_usage::MemberBurn {
            user_id: row.user_id.clone(),
            month_tokens: row.month_tokens,
            month_cost_micro_usd: row.month_cost_micro_usd,
        })
        .collect();
    let usage_request = crate::team_usage::TeamUsageRequest {
        member_ids: &member_ids,
        burns: &burns,
        policy: &policy,
        period,
        model_filter,
    };
    let usage =
        crate::team_usage::assemble(storage, live_requests, &usage_request, now_unix).await?;
    Ok(Some(AdminTeamView {
        team_id: team.id().clone(),
        name: team.name().to_owned(),
        policy,
        members,
        available_members,
        usage,
    }))
}
