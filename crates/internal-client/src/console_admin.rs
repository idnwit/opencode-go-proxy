//! Admin methods of the `/internal/console/` endpoints, split from
//! `console.rs` for file size: same [`ConsoleClient`], same trust model.

use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminPoolView, AdminTeamRow, AdminTeamView,
    ConsoleError, Period,
};
use ocp_kernel_accounts::{DownstreamKeyId, TeamId, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::{QuotaBound, QuotaPolicy};
use serde_json::Value;

use crate::console::{ConsoleClient, console_error_of};
use crate::console_parse;
use crate::console_parse_pool;

/// Serializes one quota policy into the console-internal wire shape,
/// mirroring the account service's `policy_json`/`policy_from_wire` pair.
/// The contract is the shape itself; both sides may change it only together.
fn policy_wire(policy: &QuotaPolicy) -> Value {
    let dimensions: Vec<Value> = policy
        .iter()
        .map(|(dimension, bound)| {
            let bound = match bound {
                QuotaBound::Finite(limit) => {
                    serde_json::json!({ "kind": "finite", "limit": limit })
                }
                QuotaBound::Unlimited => serde_json::json!({ "kind": "unlimited" }),
            };
            serde_json::json!({
                "dimension": dimension.wire_key(),
                "bound": bound,
            })
        })
        .collect();
    serde_json::json!({ "dimensions": dimensions })
}

impl ConsoleClient {
    /// `GET /internal/console/admin/members`.
    pub async fn admin_members(
        &self,
        member: &UserId,
    ) -> Result<Vec<AdminMemberRow>, ConsoleError> {
        self.admin_get(
            member,
            "/internal/console/admin/members",
            console_parse::parse_admin_members,
        )
        .await
    }

    /// `GET /internal/console/admin/members/{id}`.
    pub async fn admin_member(
        &self,
        member: &UserId,
        user: &UserId,
    ) -> Result<AdminMemberView, ConsoleError> {
        self.admin_get(
            member,
            &format!("/internal/console/admin/members/{}", user.as_str()),
            console_parse::parse_admin_member,
        )
        .await
    }

    /// `GET /internal/console/admin/fleet`.
    pub async fn admin_fleet(
        &self,
        member: &UserId,
        period: Period,
    ) -> Result<AdminFleetView, ConsoleError> {
        self.admin_get(
            member,
            &format!("/internal/console/admin/fleet?period={}", period.as_str()),
            console_parse::parse_admin_fleet,
        )
        .await
    }

    /// `GET /internal/console/admin/teams`.
    pub async fn admin_teams(&self, member: &UserId) -> Result<Vec<AdminTeamRow>, ConsoleError> {
        self.admin_get(
            member,
            "/internal/console/admin/teams",
            console_parse::parse_admin_teams,
        )
        .await
    }

    /// `GET /internal/console/admin/teams/{id}`.
    pub async fn admin_team(
        &self,
        member: &UserId,
        team: &ocp_kernel_accounts::TeamId,
    ) -> Result<Option<AdminTeamView>, ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::GET,
                format!("/internal/console/admin/teams/{}", team.as_str()),
                member,
                None,
            )
            .await?;
        if status == 404 {
            return Ok(None);
        }
        if status != 200 {
            return Err(console_error_of(status, &body));
        }
        console_parse::parse_admin_team(&body).map(Some)
    }

    /// `PUT /internal/console/admin/members/{id}/policy`: `None` clears the
    /// member's private policy entirely.
    pub async fn admin_set_private_policy(
        &self,
        member: &UserId,
        user: &UserId,
        policy: Option<&QuotaPolicy>,
    ) -> Result<(), ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::PUT,
                format!("/internal/console/admin/members/{}/policy", user.as_str()),
                member,
                Some(serde_json::json!({ "policy": policy.map(policy_wire) })),
            )
            .await?;
        if status == 204 || status == 200 {
            Ok(())
        } else {
            Err(console_error_of(status, &body))
        }
    }

    /// `DELETE /internal/console/admin/members/{id}/tokens/{token}`.
    pub async fn admin_revoke_token(
        &self,
        member: &UserId,
        user: &UserId,
        token: &DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::DELETE,
                format!(
                    "/internal/console/admin/members/{}/tokens/{}",
                    user.as_str(),
                    token.as_str()
                ),
                member,
                None,
            )
            .await?;
        if status == 204 || status == 200 {
            Ok(())
        } else {
            Err(console_error_of(status, &body))
        }
    }

    /// `POST /internal/console/admin/teams`: returns the generated team id.
    pub async fn admin_create_team(
        &self,
        member: &UserId,
        name: &str,
        policy: &QuotaPolicy,
    ) -> Result<TeamId, ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::POST,
                "/internal/console/admin/teams".to_owned(),
                member,
                Some(serde_json::json!({
                    "name": name,
                    "policy": policy_wire(policy),
                })),
            )
            .await?;
        if status != 200 {
            return Err(console_error_of(status, &body));
        }
        Ok(TeamId::new(
            body["team_id"].as_str().ok_or(ConsoleError::Backend)?,
        ))
    }

    /// `POST /internal/console/admin/teams/{id}/members`.
    pub async fn admin_add_team_member(
        &self,
        member: &UserId,
        team: &TeamId,
        user: &UserId,
    ) -> Result<(), ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::POST,
                format!("/internal/console/admin/teams/{}/members", team.as_str()),
                member,
                Some(serde_json::json!({ "user_id": user.as_str() })),
            )
            .await?;
        if status == 204 || status == 200 {
            Ok(())
        } else {
            Err(console_error_of(status, &body))
        }
    }

    /// `DELETE /internal/console/admin/teams/{id}/members/{user}`.
    pub async fn admin_remove_team_member(
        &self,
        member: &UserId,
        team: &TeamId,
        user: &UserId,
    ) -> Result<(), ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::DELETE,
                format!(
                    "/internal/console/admin/teams/{}/members/{}",
                    team.as_str(),
                    user.as_str()
                ),
                member,
                None,
            )
            .await?;
        if status == 204 || status == 200 {
            Ok(())
        } else {
            Err(console_error_of(status, &body))
        }
    }

    /// `GET /internal/console/admin/pool`: the last-known pool view.
    pub async fn admin_pool(&self, member: &UserId) -> Result<AdminPoolView, ConsoleError> {
        self.admin_get(
            member,
            "/internal/console/admin/pool",
            console_parse_pool::parse_admin_pool,
        )
        .await
    }

    /// `POST /internal/console/admin/pool/keys`: stores one upstream key,
    /// active in the proxy pool on the next sync round.
    pub async fn admin_add_pool_key(
        &self,
        member: &UserId,
        secret: &str,
    ) -> Result<(), ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::POST,
                "/internal/console/admin/pool/keys".to_owned(),
                member,
                Some(serde_json::json!({ "key": secret })),
            )
            .await?;
        if status == 204 || status == 200 {
            Ok(())
        } else {
            Err(console_error_of(status, &body))
        }
    }

    /// `POST /internal/console/admin/pool/keys/{id}/enabled`.
    pub async fn admin_set_pool_key_enabled(
        &self,
        member: &UserId,
        key: &KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::POST,
                format!("/internal/console/admin/pool/keys/{}/enabled", key.as_str()),
                member,
                Some(serde_json::json!({ "enabled": enabled })),
            )
            .await?;
        if status == 204 || status == 200 {
            Ok(())
        } else {
            Err(console_error_of(status, &body))
        }
    }

    async fn admin_get<T>(
        &self,
        member: &UserId,
        path: &str,
        parse: fn(&Value) -> Result<T, ConsoleError>,
    ) -> Result<T, ConsoleError> {
        let (status, body) = self
            .send(reqwest::Method::GET, path.to_owned(), member, None)
            .await?;
        if status != 200 {
            return Err(console_error_of(status, &body));
        }
        parse(&body)
    }
}
