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
