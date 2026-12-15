//! Admin wire routing: paths inside `/admin/` mapped to typed operations.
//!
//! The edge-api `AdminRequest` carries a path, headers, and a body but no
//! method. Routes are therefore methodless: every spec path shape maps to
//! exactly one operation, and where one path serves a read and a mutation the
//! presence of a request body selects the mutation. Dates parse as exact
//! `YYYY-MM-DD`; everything malformed fails closed with 400.

use ocp_edge_api::{AdminRequest, AdminResponse, DownstreamHeader};
use ocp_kernel_accounts::{DownstreamKeyId, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageGroup, UsageStore};
use serde_json::Value;

use crate::date::parse_utc_date_ms;
use crate::error::AdminError;
use crate::json;
use crate::service::AdminService;
use crate::wire_directory as directory;

/// Routes one authenticated machine admin request to its typed operation.
///
/// Authentication is enforced outside this service: admin keys live in static
/// configuration (`docs/specs/core/03-accounts.md` rule 3), so the transport
/// or composition root validates the bearer before dispatching here.
pub async fn route<S>(
    service: &AdminService<S>,
    request: &AdminRequest,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let (path, query) = request
        .path()
        .split_once('?')
        .unwrap_or((request.path(), ""));
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let body = request.body();
    match segments.as_slice() {
        ["admin", "usage"] => usage_response(service, query).await,
        ["admin", "pool"] => pool_response(service),
        ["admin", "pool", "keys"] if body.is_empty() => list_upstream_keys(service).await,
        ["admin", "pool", "keys"] => add_upstream_key(service, body).await,
        ["admin", "pool", "keys", id, "disable"] => set_upstream_key(service, id, false).await,
        ["admin", "pool", "keys", id, "enable"] => set_upstream_key(service, id, true).await,
        ["admin", "keys", id] => revoke_downstream_key(service, id).await,
        ["admin", "users", id, "keys"] if body.is_empty() => list_user_keys(service, id).await,
        ["admin", "users", id, "keys"] => create_user_key(service, id, body).await,
        ["admin", "users", id, "policy"] if body.is_empty() => {
            get_private_policy(service, id).await
        }
        ["admin", "users", id, "policy"] => set_private_policy(service, id, body).await,
        ["admin", "users", id, "quota"] => effective_quota(service, id).await,
        ["admin", "users", id, "disable"] => {
            directory::set_member_enabled(service, id, false).await
        }
        ["admin", "users", id, "enable"] => directory::set_member_enabled(service, id, true).await,
        ["admin", "users"] => directory::list_members(service).await,
        ["admin", "users", id] => directory::member_detail(service, id).await,
        ["admin", "teams"] if body.is_empty() => directory::list_teams(service).await,
        ["admin", "teams"] => directory::create_team(service, body).await,
        ["admin", "teams", id] if body.is_empty() => directory::team_detail(service, id).await,
        ["admin", "teams", id] => directory::replace_team(service, id, body).await,
        ["admin", "teams", id, "members"] if !body.is_empty() => {
            directory::add_team_member(service, id, body).await
        }
        ["admin", "teams", id, "members", user] => {
            directory::remove_team_member(service, id, user).await
        }
        _ => Err(AdminError::NotFound("admin route")),
    }
}

/// Builds one JSON response with the json content type.
pub(crate) fn respond(status: u16, value: Value) -> Result<AdminResponse, AdminError> {
    let body = serde_json::to_vec(&value).map_err(|_| AdminError::BackendUnavailable)?;
    Ok(AdminResponse::new(
        status,
        vec![DownstreamHeader::new(
            "content-type".to_owned(),
            "application/json".to_owned(),
        )],
        body,
    ))
}

/// Builds the upstream-shaped error envelope response for one admin error.
pub fn error_response(error: &AdminError) -> AdminResponse {
    let envelope = serde_json::json!({
        "type": "error",
        "error": {
            "type": error.code(),
            "message": error.message(),
        }
    });
    // Serialization of a fixed-shape envelope cannot fail.
    let body = serde_json::to_vec(&envelope).unwrap_or_default();
    AdminResponse::new(
        error.status(),
        vec![DownstreamHeader::new(
            "content-type".to_owned(),
            "application/json".to_owned(),
        )],
        body,
    )
}

/// Parses a JSON request body.
pub(crate) fn parse_body(body: &[u8]) -> Result<Value, AdminError> {
    serde_json::from_slice(body).map_err(|_| AdminError::InvalidInput("body must be valid JSON"))
}

/// Reads one required string field from a JSON object body.
pub(crate) fn required_string<'a>(body: &'a Value, field: &str) -> Result<&'a str, AdminError> {
    body.get(field)
        .and_then(Value::as_str)
        .ok_or(AdminError::InvalidInput("missing required string field"))
}

async fn usage_response<S>(
    service: &AdminService<S>,
    query: &str,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let mut from = None;
    let mut to = None;
    let mut group = UsageGroup::User;
    let mut user = None;
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = pair
            .split_once('=')
            .ok_or(AdminError::InvalidInput("malformed query parameter"))?;
        match key {
            "from" => {
                from = Some(
                    parse_utc_date_ms(value)
                        .ok_or(AdminError::InvalidInput("`from` must be YYYY-MM-DD"))?,
                )
            }
            "to" => {
                to = Some(
                    parse_utc_date_ms(value)
                        .ok_or(AdminError::InvalidInput("`to` must be YYYY-MM-DD"))?,
                )
            }
            "group" => {
                group = match value {
                    "user" => UsageGroup::User,
                    "model" => UsageGroup::Model,
                    "day" => UsageGroup::Day,
                    _ => {
                        return Err(AdminError::InvalidInput(
                            "`group` must be user, model, or day",
                        ));
                    }
                }
            }
            "user" => user = Some(UserId::new(value)),
            _ => return Err(AdminError::InvalidInput("unknown query parameter")),
        }
    }
    let (default_from, default_to) = service.current_month_window_ms();
    let rows = service
        .usage(
            user,
            from.unwrap_or(default_from),
            to.unwrap_or(default_to),
            group,
        )
        .await?;
    let rows: Vec<Value> = rows
        .iter()
        .map(|row| {
            serde_json::json!({
                "group": row.group(),
                "requests": row.requests(),
                "input_tokens": row.input_tokens(),
                "output_tokens": row.output_tokens(),
                "cache_read": row.cache_read_tokens(),
                "cost": row.cost_micro_usd(),
                "allowance": row.allowance(),
            })
        })
        .collect();
    respond(200, serde_json::json!({ "rows": rows }))
}

fn pool_response<S>(service: &AdminService<S>) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    respond(200, json::pool_status_to_json(&service.pool_status()))
}

async fn list_upstream_keys<S>(service: &AdminService<S>) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let keys = service.list_upstream_keys().await?;
    respond(200, json::upstream_keys_to_json(&keys))
}

async fn add_upstream_key<S>(
    service: &AdminService<S>,
    body: &[u8],
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let body = parse_body(body)?;
    let secret = required_string(&body, "key")?;
    let view = service.add_upstream_key(secret).await?;
    respond(
        201,
        serde_json::json!({
            "id": view.id().as_str(),
            "enabled": view.enabled(),
            "created_at_unix": view.created_at_unix(),
        }),
    )
}

async fn set_upstream_key<S>(
    service: &AdminService<S>,
    id: &str,
    enabled: bool,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    service
        .set_upstream_key_enabled(&KeyId::new(id), enabled)
        .await?;
    respond(200, serde_json::json!({ "id": id, "enabled": enabled }))
}

async fn revoke_downstream_key<S>(
    service: &AdminService<S>,
    id: &str,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    service
        .revoke_downstream_key(&DownstreamKeyId::new(id))
        .await?;
    respond(200, serde_json::json!({ "id": id, "revoked": true }))
}

async fn list_user_keys<S>(service: &AdminService<S>, id: &str) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let keys = service.list_downstream_keys(&UserId::new(id)).await?;
    respond(200, json::downstream_keys_to_json(&keys))
}

async fn create_user_key<S>(
    service: &AdminService<S>,
    id: &str,
    body: &[u8],
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let body = parse_body(body)?;
    let name = TokenName::new(required_string(&body, "name")?)
        .map_err(|_| AdminError::InvalidInput("token name must be 1–64 characters"))?;
    let creation = service.create_user_token(&UserId::new(id), name).await?;
    respond(201, json::token_creation_to_json(&creation))
}

async fn get_private_policy<S>(
    service: &AdminService<S>,
    id: &str,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let policy = service.private_policy(&UserId::new(id)).await?;
    let value = policy.as_ref().map_or(Value::Null, json::policy_to_json);
    respond(200, serde_json::json!({ "policy": value }))
}

async fn set_private_policy<S>(
    service: &AdminService<S>,
    id: &str,
    body: &[u8],
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let body = parse_body(body)?;
    let policy_value = body
        .get("policy")
        .ok_or(AdminError::InvalidInput("missing `policy` field"))?;
    let policy = if policy_value.is_null() {
        None
    } else {
        Some(json::policy_from_json(policy_value)?)
    };
    service.set_private_policy(&UserId::new(id), policy).await?;
    respond(200, serde_json::json!({ "user": id, "policy_set": true }))
}

async fn effective_quota<S>(
    service: &AdminService<S>,
    id: &str,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let quota = service.effective_quota(&UserId::new(id)).await?;
    let mut dimensions = serde_json::Map::new();
    for (dimension, bound) in quota.iter() {
        let key = match dimension {
            ocp_kernel_quota::Dimension::TokensTotal => "tokens.total".to_owned(),
            ocp_kernel_quota::Dimension::CostTotal => "cost.total".to_owned(),
            ocp_kernel_quota::Dimension::TokensModel(m) => format!("tokens.models.{}", m.as_str()),
            ocp_kernel_quota::Dimension::CostModel(m) => format!("cost.models.{}", m.as_str()),
        };
        let value = match bound {
            ocp_kernel_quota::QuotaBound::Unlimited => Value::Null,
            ocp_kernel_quota::QuotaBound::Finite(amount) => serde_json::json!(amount),
        };
        dimensions.insert(key, value);
    }
    respond(
        200,
        serde_json::json!({
            "user": id,
            "source_count": quota.source_count(),
            "dimensions": Value::Object(dimensions),
        }),
    )
}
