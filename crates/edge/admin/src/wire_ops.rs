//! Wire handlers for usage stats, pool keys, downstream keys, and member
//! quota/policy operations. Routing lives in `wire.rs`; these are the typed
//! operations it dispatches to.

use ocp_edge_api::AdminResponse;
use ocp_kernel_accounts::{DownstreamKeyId, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageGroup, UsageStore};
use serde_json::Value;

use crate::date::parse_utc_date_ms;
use crate::error::AdminError;
use crate::json;
use crate::service::AdminService;
use crate::wire::{parse_body, required_string, respond};

pub(crate) async fn usage_response<S>(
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

pub(crate) fn pool_response<S>(service: &AdminService<S>) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    respond(200, json::pool_status_to_json(&service.pool_status()))
}

pub(crate) async fn list_upstream_keys<S>(
    service: &AdminService<S>,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let keys = service.list_upstream_keys().await?;
    respond(200, json::upstream_keys_to_json(&keys))
}

pub(crate) async fn add_upstream_key<S>(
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

pub(crate) async fn set_upstream_key<S>(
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

pub(crate) async fn revoke_downstream_key<S>(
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

pub(crate) async fn list_user_keys<S>(
    service: &AdminService<S>,
    id: &str,
) -> Result<AdminResponse, AdminError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    let keys = service.list_downstream_keys(&UserId::new(id)).await?;
    respond(200, json::downstream_keys_to_json(&keys))
}

pub(crate) async fn create_user_key<S>(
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

pub(crate) async fn get_private_policy<S>(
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

pub(crate) async fn set_private_policy<S>(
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

pub(crate) async fn effective_quota<S>(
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
