//! `Member` use cases of the console application service.

use super::*;
use crate::tokens as token_ops;

impl<S, U> ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
{
    /// Reads one page of the member's request history.
    ///
    /// NOTE(storage-gap): the usage contract exposes no cursor-aware scan, so
    /// pagination walks a bounded newest-first window of [`SCAN_LIMIT`]
    /// records; the cursor is a position inside that window.
    pub async fn request_history(
        &self,
        identity: &ConsoleIdentity,
        filters: &RequestFilters,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<HistoryPage, ConsoleError> {
        let user = identity.user_id();
        let records = self.live_requests.recent_for_user(user, SCAN_LIMIT);
        let names = token_ops::token_name_map(self.storage(), user).await?;
        let rows: Vec<RequestRow> = records
            .iter()
            .map(|entry| RequestRow::from_live(entry, None).with_token_lookup(&names))
            .collect();
        let mut models: Vec<String> = rows.iter().filter_map(|row| row.model.clone()).collect();
        models.sort();
        models.dedup();
        let tokens_list: Vec<(String, String)> = self
            .list_tokens(identity)
            .await?
            .iter()
            .map(|row| (row.id.as_str().to_owned(), row.name.clone()))
            .collect();
        let (rows, next_cursor) = paginate(rows, filters, cursor, limit);
        Ok(HistoryPage {
            rows,
            next_cursor,
            models,
            tokens: tokens_list,
        })
    }

    /// Reads one request by id for the read-only detail drawer.
    ///
    /// Members only see their own entries; admins may open any member's
    /// entry, so the drawer works from admin drill-downs (`04-usage-views.md`
    /// rule 3: reachable on every page that renders request history).
    /// Returns `None` when the id is absent or owned by another member.
    pub async fn request_by_id(
        &self,
        identity: &ConsoleIdentity,
        id: &str,
    ) -> Result<Option<RequestRow>, ConsoleError> {
        let entry = if identity.role() == Role::Admin {
            self.live_requests
                .recent_all()
                .into_iter()
                .find(|entry| entry.id == id)
        } else {
            self.live_requests
                .recent_for_user(identity.user_id(), SCAN_LIMIT)
                .into_iter()
                .find(|entry| entry.id == id && entry.user_id == *identity.user_id())
        };
        let Some(entry) = entry else {
            return Ok(None);
        };
        let names = token_ops::token_name_map(self.storage(), &entry.user_id).await?;
        Ok(Some(
            RequestRow::from_live(&entry, None).with_token_lookup(&names),
        ))
    }

    /// Builds the admin fleet usage view for the selected period.
    pub async fn admin_fleet(
        &self,
        identity: &ConsoleIdentity,
        period: Period,
    ) -> Result<admin::AdminFleetView, ConsoleError> {
        require_admin(identity)?;
        let (from_ms, to_ms) = period.window_ms(self.now_unix());
        admin::fleet(self.storage(), from_ms, to_ms).await
    }

    /// Replaces a member's private quota policy; admin only.
    ///
    /// `docs/specs/console/02-quota.md` admin rule 2: enforcement recomputes
    /// from sources on every check, so a storage write applies within the
    /// propagation budget without restart.
    pub async fn set_private_policy(
        &self,
        identity: &ConsoleIdentity,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .set_private_policy(user, policy)
            .await
            .map_err(|_| ConsoleError::Backend)
    }

    /// Lists members with quota composition for the admin members page.
    pub async fn admin_members_list(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<Vec<admin::AdminMemberRow>, ConsoleError> {
        require_admin(identity)?;
        admin::members_list(self.storage(), self.now_unix()).await
    }

    /// Sets one member's console role; admin only.
    ///
    /// `docs/specs/console/01-identity.md` users-and-roles rule 11: an admin
    /// cannot demote their own account, and the last active admin cannot be
    /// demoted.
    pub async fn set_member_role(
        &self,
        identity: &ConsoleIdentity,
        target: &UserId,
        role: Role,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        if target == identity.user_id() && role == Role::Member {
            return Err(ConsoleError::Forbidden);
        }
        let member = self
            .storage()
            .find_member(target)
            .await
            .map_err(|_| ConsoleError::Backend)?
            .ok_or(ConsoleError::NotFound)?;
        if member.role() == Role::Admin
            && role == Role::Member
            && member.enabled()
            && self.active_admin_count().await? <= 1
        {
            return Err(ConsoleError::Conflict);
        }
        self.storage()
            .set_member_role(target, role)
            .await
            .map_err(map_not_found_or_backend)
    }

    /// Sets whether one member is enabled for console and inference; admin
    /// only.
    ///
    /// `docs/specs/console/01-identity.md` users-and-roles rule 11: an admin
    /// cannot deactivate their own account, and the last active admin cannot
    /// be deactivated.
    pub async fn set_member_enabled(
        &self,
        identity: &ConsoleIdentity,
        target: &UserId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        if target == identity.user_id() && !enabled {
            return Err(ConsoleError::Forbidden);
        }
        let member = self
            .storage()
            .find_member(target)
            .await
            .map_err(|_| ConsoleError::Backend)?
            .ok_or(ConsoleError::NotFound)?;
        if !enabled
            && member.enabled()
            && member.role() == Role::Admin
            && self.active_admin_count().await? <= 1
        {
            return Err(ConsoleError::Conflict);
        }
        self.storage()
            .set_member_enabled(target, enabled)
            .await
            .map_err(map_not_found_or_backend)
    }

    /// Counts members that are both admin and enabled — the pool the
    /// last-active-admin guard protects.
    async fn active_admin_count(&self) -> Result<usize, ConsoleError> {
        let members = self
            .storage()
            .list_members()
            .await
            .map_err(|_| ConsoleError::Backend)?;
        Ok(members
            .iter()
            .filter(|member| member.role() == Role::Admin && member.enabled())
            .count())
    }

    /// Toggles request-body tracing for one member; admin only.
    pub async fn set_member_trace_enabled(
        &self,
        identity: &ConsoleIdentity,
        target: &UserId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        self.storage()
            .set_member_trace_enabled(target, enabled)
            .await
            .map_err(map_not_found_or_backend)
    }

    /// Toggles request-body tracing for one downstream token; owner or admin.
    pub async fn set_token_trace_enabled(
        &self,
        identity: &ConsoleIdentity,
        token: &DownstreamKeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        if identity.role() != Role::Admin {
            let owned = self
                .storage()
                .list_tokens(identity.user_id())
                .await
                .map_err(|_| ConsoleError::Backend)?;
            if !owned.iter().any(|existing| existing.id() == token) {
                return Err(ConsoleError::NotFound);
            }
        }
        self.storage()
            .set_token_trace_enabled(token, enabled)
            .await
            .map_err(map_not_found_or_backend)
    }
}
