//! Typed client of the `/internal/console/` endpoints.
//!
//! The thin console binary renders server-side HTML with no storage adapter:
//! every business read and mutation crosses this client, authenticated with
//! the service token plus the trusted `x-ocp-member` header
//! (`docs/specs/core/06-account-service.md` member-and-admin rule 1). The
//! client never trusts a role or email claim over the wire — it forwards the
//! verified user id, and the account service re-resolves identity from
//! storage on every call.

use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminTeamRow, AdminTeamView, ConsoleError,
    DashboardView, HistoryPage, Period, RequestFilters, TokenCreation, TokenRow,
};
use ocp_kernel_accounts::{DownstreamKeyId, TokenName, UserId, hash_token};
use serde_json::Value;

use crate::client::InternalClient;
use crate::console_parse;

/// The trusted member header name; mirrors the server-side constant of the
/// account service. Duplicated deliberately: the contract is the header
/// name itself, documented in `06-account-service.md` member-and-admin
/// rule 1, and neither crate should depend on the other's server internals.
pub const MEMBER_HEADER: &str = "x-ocp-member";

/// Thin-console client over the account service console endpoints.
///
/// Cheap to clone; shares the underlying `reqwest` connection pool through
/// the wrapped [`InternalClient`].
#[derive(Clone)]
pub struct ConsoleClient {
    inner: InternalClient,
}

/// Maps an error response body to the matching console error when possible.
fn console_error_of(status: u16, body: &Value) -> ConsoleError {
    let code = body["error"].as_str().unwrap_or_default();
    match code {
        "console_unauthenticated" => ConsoleError::Unauthenticated,
        "console_forbidden" => ConsoleError::Forbidden,
        "console_not_found" => ConsoleError::NotFound,
        "console_conflict" => ConsoleError::Conflict,
        "invalid_console_input" => ConsoleError::InvalidInput,
        _ => match status {
            401 => ConsoleError::Unauthenticated,
            403 => ConsoleError::Forbidden,
            404 => ConsoleError::NotFound,
            409 => ConsoleError::Conflict,
            400 => ConsoleError::InvalidInput,
            _ => ConsoleError::Backend,
        },
    }
}

impl ConsoleClient {
    /// Wraps one internal API client with the console endpoint surface.
    pub fn new(inner: InternalClient) -> Self {
        Self { inner }
    }

    async fn send(
        &self,
        method: reqwest::Method,
        path: String,
        member: &UserId,
        body: Option<Value>,
    ) -> Result<(u16, Value), ConsoleError> {
        let url = format!("{}{}", self.inner.base_url(), path);
        let http = self.inner.http();
        let request = http
            .request(method, url)
            .bearer_auth(self.inner.token_expose())
            .header(MEMBER_HEADER, member.as_str());
        let request = match body {
            Some(body) => request.json(&body),
            None => request,
        };
        // One deadline covers connect, send, headers, and the response body;
        // a peer must not hold a console page render open after `send()`.
        let work = async {
            let response = request.send().await.map_err(|_| ConsoleError::Backend)?;
            let status = response.status().as_u16();
            let text = response.text().await.map_err(|_| ConsoleError::Backend)?;
            let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            Ok((status, parsed))
        };
        match tokio::time::timeout(std::time::Duration::from_secs(10), work).await {
            Ok(result) => result,
            Err(_) => {
                tracing::warn!("console endpoint deadline exceeded");
                Err(ConsoleError::Backend)
            }
        }
    }

    /// `POST /internal/console/provision`: first-sign-in member provisioning.
    pub async fn provision(
        &self,
        member: &UserId,
        subject: &str,
        email: &str,
        display_name: &str,
        org_role: Option<&str>,
    ) -> Result<(), ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::POST,
                "/internal/console/provision".to_owned(),
                member,
                Some(serde_json::json!({
                    "subject": subject,
                    "email": email,
                    "display_name": display_name,
                    "org_role": org_role,
                })),
            )
            .await?;
        if status == 204 || status == 200 {
            Ok(())
        } else {
            Err(console_error_of(status, &body))
        }
    }

    /// `GET /internal/console/dashboard`.
    pub async fn dashboard(
        &self,
        member: &UserId,
        period: Period,
    ) -> Result<DashboardView, ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::GET,
                format!("/internal/console/dashboard?period={}", period.as_str()),
                member,
                None,
            )
            .await?;
        if status != 200 {
            return Err(console_error_of(status, &body));
        }
        console_parse::parse_dashboard(&body)
    }

    /// `GET /internal/console/tokens`.
    pub async fn list_tokens(&self, member: &UserId) -> Result<Vec<TokenRow>, ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::GET,
                "/internal/console/tokens".to_owned(),
                member,
                None,
            )
            .await?;
        if status != 200 {
            return Err(console_error_of(status, &body));
        }
        console_parse::parse_token_list(&body)
    }

    /// `POST /internal/console/tokens`: returns the single plaintext reveal.
    ///
    /// The token hash is client-reconstructable because hashing is a pure
    /// function of the plaintext — no server secret participates.
    pub async fn create_token(
        &self,
        member: &UserId,
        name: &TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::POST,
                "/internal/console/tokens".to_owned(),
                member,
                Some(serde_json::json!({ "name": name.as_str() })),
            )
            .await?;
        if status != 200 {
            return Err(console_error_of(status, &body));
        }
        let plaintext = ocp_kernel_accounts::PlaintextToken::new(
            body["plaintext"].as_str().ok_or(ConsoleError::Backend)?,
        )
        .map_err(|_| ConsoleError::Backend)?;
        let metadata = ocp_kernel_accounts::DownstreamToken::new(
            DownstreamKeyId::new(body["id"].as_str().ok_or(ConsoleError::Backend)?),
            member.clone(),
            TokenName::new(body["name"].as_str().ok_or(ConsoleError::Backend)?)
                .map_err(|_| ConsoleError::Backend)?,
            hash_token(&plaintext),
            ocp_kernel_accounts::TokenStatus::Active,
            body["created_at_unix"]
                .as_u64()
                .ok_or(ConsoleError::Backend)?,
            None,
        );
        Ok(TokenCreation::new(metadata, plaintext))
    }

    /// `DELETE /internal/console/tokens/{id}`.
    pub async fn revoke_token(
        &self,
        member: &UserId,
        token: &DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        let (status, body) = self
            .send(
                reqwest::Method::DELETE,
                format!("/internal/console/tokens/{}", token.as_str()),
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

    /// `GET /internal/console/requests` with the URL-persisted filter set.
    pub async fn requests(
        &self,
        member: &UserId,
        filters: &RequestFilters,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<HistoryPage, ConsoleError> {
        let mut query = format!("limit={limit}");
        if let Some(model) = &filters.model {
            query.push_str(&format!("&model={}", encode(model)));
        }
        if let Some(token) = &filters.token {
            query.push_str(&format!("&token={}", encode(token)));
        }
        if let Some(status) = filters.status {
            let key = match status {
                ocp_kernel_metering::UsageStatus::Completed => "completed",
                ocp_kernel_metering::UsageStatus::Incomplete => "incomplete",
                ocp_kernel_metering::UsageStatus::Failed => "failed",
            };
            query.push_str(&format!("&status={key}"));
        }
        if let Some(from) = filters.from_ms {
            query.push_str(&format!("&from_ms={from}"));
        }
        if let Some(to) = filters.to_ms {
            query.push_str(&format!("&to_ms={to}"));
        }
        if let Some(cursor) = cursor {
            query.push_str(&format!("&cursor={}", encode(cursor)));
        }
        let (status, body) = self
            .send(
                reqwest::Method::GET,
                format!("/internal/console/requests?{query}"),
                member,
                None,
            )
            .await?;
        if status != 200 {
            return Err(console_error_of(status, &body));
        }
        console_parse::parse_history(&body)
    }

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

/// Minimal percent-encoding for query values: filter values are member-owned
/// strings (model ids, token names) and must not corrupt the query string.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
