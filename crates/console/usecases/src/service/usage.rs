//! `Usage` use cases of the console application service.

use super::*;
use ocp_storage_contract::TimeSeriesStore;

impl<S, U> ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + TimeSeriesStore,
    U: UpstreamClient,
{
    /// Builds one member's dashboard for the selected period.
    ///
    /// The traffic chart reads the minute-grain timeseries counters, so the
    /// assembly requires the time-series port alongside the billing stores.
    pub async fn member_dashboard(
        &self,
        identity: &ConsoleIdentity,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<DashboardView, ConsoleError> {
        assemble(
            self.storage(),
            &*self.live_requests,
            identity.user_id(),
            period,
            model_filter,
            self.now_unix(),
        )
        .await
    }

    /// Builds the admin drill-down for one member, embedding the same usage
    /// anatomy the member sees (`04-usage-views.md` unified anatomy).
    pub async fn admin_member(
        &self,
        identity: &ConsoleIdentity,
        user: &UserId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<admin::AdminMemberView, ConsoleError> {
        require_admin(identity)?;
        admin::member_detail(
            self.storage(),
            &*self.live_requests,
            user,
            period,
            model_filter,
            self.now_unix(),
        )
        .await
    }

    /// Builds the admin team detail view with the unified usage anatomy
    /// derived at query time over current members.
    pub async fn admin_team_detail(
        &self,
        identity: &ConsoleIdentity,
        team: &ocp_kernel_accounts::TeamId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<Option<crate::admin_teams::AdminTeamView>, ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::team_detail(
            self.storage(),
            &*self.live_requests,
            team,
            period,
            model_filter,
            self.now_unix(),
        )
        .await
    }

    /// Builds the downstream-token usage detail view (`/tokens/{id}`).
    ///
    /// Ownership resolves inside the assembly: a token foreign to the
    /// requester is `NotFound` before any usage read runs.
    pub async fn token_usage(
        &self,
        identity: &ConsoleIdentity,
        token: &DownstreamKeyId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<crate::token_usage::TokenUsageView, ConsoleError> {
        crate::token_usage::assemble(
            self.storage(),
            &*self.live_requests,
            identity,
            token,
            period,
            model_filter,
            self.now_unix(),
        )
        .await
    }
}
