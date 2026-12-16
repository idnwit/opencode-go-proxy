//! Wire handlers for the member and team directory under `/admin/users`
//! and `/admin/teams`.
//!
//! Shapes follow `docs/specs/core/05-admin-api.md` (user listing and
//! enablement toggles) and the team model of `docs/specs/console/05-teams.md`
//! (bare memberships, per-member allocation policy). Responses carry member
//! metadata only; Clerk subjects stay inside the storage boundary.

use ocp_edge_api::AdminResponse;
use ocp_kernel_accounts::{Member, Role, Team, TeamId, UserId};
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};
use serde_json::Value;

use crate::error::AdminError;
use crate::json;
use crate::service::AdminService;
use crate::wire::{parse_body, required_string, respond};

/// Serializes one member row without identity-provider internals.
fn member_json(member: &Member) -> Value {
    serde_json::json!({
        "id": member.id().as_str(),
        "email": member.email(),
        "display_name": member.display_name(),
        "role": match member.role() {
            Role::Member => "member",
            Role::Admin => "admin",
        },
        "enabled": member.enabled(),
    })
}

/// Serializes one team row with its member count.
fn team_json(team: &Team, member_count: usize) -> Value {
    serde_json::json!({
        "id": team.id().as_str(),
        "name": team.name(),
        "policy": json::policy_to_json(team.policy()),
        "created_at_unix": team.created_at_unix(),
        "member_count": member_count,
    })
}

/// `GET /admin/users`: lists members with enabled flags, sorted by id.
pub async fn list_members<S>(service: &AdminService<S>) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let members = service.list_members().await?;
    let rows: Vec<Value> = members.iter().map(member_json).collect();
    respond(200, serde_json::json!({ "users": rows }))
}

/// `GET /admin/users/<id>`: reads one member with their team ids.
pub async fn member_detail<S>(
    service: &AdminService<S>,
    id: &str,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let user = UserId::new(id);
    let member = service.read_member(&user).await?;
    let memberships = service.member_memberships(&user).await?;
    let teams: Vec<&str> = memberships.iter().map(|m| m.team_id().as_str()).collect();
    let mut row = member_json(&member);
    row["teams"] = serde_json::json!(teams);
    respond(200, row)
}

/// `POST /admin/users/<id>/disable` and `/enable`: toggles one member.
pub async fn set_member_enabled<S>(
    service: &AdminService<S>,
    id: &str,
    enabled: bool,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    service
        .set_member_enabled(&UserId::new(id), enabled)
        .await?;
    respond(200, serde_json::json!({ "id": id, "enabled": enabled }))
}

/// `GET /admin/teams`: lists teams with member counts, sorted by id.
pub async fn list_teams<S>(service: &AdminService<S>) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let teams = service.list_teams().await?;
    let mut rows = Vec::with_capacity(teams.len());
    for team in &teams {
        let count = service.team_memberships(team.id()).await?.len();
        rows.push(team_json(team, count));
    }
    respond(200, serde_json::json!({ "teams": rows }))
}

/// `GET /admin/teams/<id>`: reads one team with its member ids.
pub async fn team_detail<S>(
    service: &AdminService<S>,
    id: &str,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let team = service.read_team(&TeamId::new(id)).await?;
    let memberships = service.team_memberships(team.id()).await?;
    let members: Vec<&str> = memberships.iter().map(|m| m.user_id().as_str()).collect();
    let mut row = team_json(&team, members.len());
    row["members"] = serde_json::json!(members);
    respond(200, row)
}

/// `POST /admin/teams`: creates one team with a generated id.
pub async fn create_team<S>(
    service: &AdminService<S>,
    body: &[u8],
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let body = parse_body(body)?;
    let name = required_string(&body, "name")?.to_owned();
    let policy = team_policy(&body)?;
    let id = service.create_team(name, policy).await?;
    respond(201, serde_json::json!({ "id": id.as_str() }))
}

/// Replaces one team's name and policy, preserving its creation time.
pub async fn replace_team<S>(
    service: &AdminService<S>,
    id: &str,
    body: &[u8],
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let body = parse_body(body)?;
    let name = required_string(&body, "name")?.to_owned();
    let policy = team_policy(&body)?;
    service.replace_team(&TeamId::new(id), name, policy).await?;
    respond(200, serde_json::json!({ "id": id, "updated": true }))
}

/// Reads the optional `policy` field of a team body; absent means empty.
fn team_policy(body: &Value) -> Result<QuotaPolicy, AdminError> {
    match body.get("policy") {
        Some(value) => json::policy_from_json(value),
        None => Ok(QuotaPolicy::empty()),
    }
}

/// Adds one bare membership; allocation counts at once.
pub async fn add_team_member<S>(
    service: &AdminService<S>,
    id: &str,
    body: &[u8],
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let body = parse_body(body)?;
    let user = required_string(&body, "user")?;
    service
        .add_team_member(&TeamId::new(id), &UserId::new(user))
        .await?;
    respond(
        200,
        serde_json::json!({ "team": id, "user": user, "added": true }),
    )
}

/// Removes one membership; allocation stops counting immediately.
/// `POST /admin/teams/<id>/members/<user>`: bare membership add per
/// `docs/specs/core/05-admin-api.md`; no body, the path names the user.
pub async fn add_team_member_bare<S>(
    service: &AdminService<S>,
    id: &str,
    user: &str,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    service
        .add_team_member(&TeamId::new(id), &UserId::new(user))
        .await?;
    respond(
        200,
        serde_json::json!({ "team": id, "user": user, "added": true }),
    )
}

pub async fn remove_team_member<S>(
    service: &AdminService<S>,
    id: &str,
    user: &str,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    service
        .remove_team_member(&TeamId::new(id), &UserId::new(user))
        .await?;
    respond(
        200,
        serde_json::json!({ "team": id, "user": user, "removed": true }),
    )
}
