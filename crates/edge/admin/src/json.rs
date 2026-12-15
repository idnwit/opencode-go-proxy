//! JSON codecs for admin wire bodies and responses.
//!
//! Wire shapes derive from `docs/specs/core/05-admin-api.md` and the console
//! quota model in `docs/specs/console/02-quota.md`. Quota policies serialize
//! as flat objects mapping dimension keys (`tokens.total`,
//! `tokens.models.<id>`, `cost.total`, `cost.models.<id>`) to a finite
//! integer or `null` for unlimited.

use ocp_kernel_keypool::{KeyLifecycle, KeyStatus, MeterSnapshot};
use ocp_kernel_quota::{Dimension, ModelId, QuotaBound, QuotaPolicy};
use serde_json::{Map, Value, json};

use crate::error::AdminError;
use crate::views::{DownstreamKeyView, TokenCreation, UpstreamKeyView};

/// Parses one quota policy object; an empty object is an empty policy.
pub fn policy_from_json(value: &Value) -> Result<QuotaPolicy, AdminError> {
    let object = value
        .as_object()
        .ok_or(AdminError::InvalidInput("policy must be a JSON object"))?;
    let mut dimensions = std::collections::BTreeMap::new();
    for (key, bound) in object {
        let dimension = parse_dimension(key)?;
        let bound = if bound.is_null() {
            QuotaBound::Unlimited
        } else {
            let amount = bound.as_u64().ok_or(AdminError::InvalidInput(
                "dimension bounds must be null or unsigned integer",
            ))?;
            QuotaBound::Finite(amount)
        };
        dimensions.insert(dimension, bound);
    }
    Ok(QuotaPolicy::from_dimensions(dimensions))
}

/// Parses one dimension key such as `tokens.total` or `cost.models.<id>`.
fn parse_dimension(key: &str) -> Result<Dimension, AdminError> {
    let model = |id: &str| -> Result<ModelId, AdminError> {
        ModelId::new(id).map_err(|_| AdminError::InvalidInput("invalid model id in dimension"))
    };
    if key == "tokens.total" {
        return Ok(Dimension::TokensTotal);
    }
    if key == "cost.total" {
        return Ok(Dimension::CostTotal);
    }
    if let Some(id) = key.strip_prefix("tokens.models.") {
        return Ok(Dimension::TokensModel(model(id)?));
    }
    if let Some(id) = key.strip_prefix("cost.models.") {
        return Ok(Dimension::CostModel(model(id)?));
    }
    Err(AdminError::InvalidInput("unknown quota dimension key"))
}

/// Serializes one quota policy to its flat dimension object.
pub fn policy_to_json(policy: &QuotaPolicy) -> Value {
    let mut object = Map::new();
    for (dimension, bound) in policy.iter() {
        let key = dimension_key(dimension);
        let value = match bound {
            QuotaBound::Unlimited => Value::Null,
            QuotaBound::Finite(amount) => json!(amount),
        };
        object.insert(key, value);
    }
    Value::Object(object)
}

/// Formats one dimension as its wire key.
fn dimension_key(dimension: &Dimension) -> String {
    match dimension {
        Dimension::TokensTotal => "tokens.total".to_owned(),
        Dimension::CostTotal => "cost.total".to_owned(),
        Dimension::TokensModel(id) => format!("tokens.models.{}", id.as_str()),
        Dimension::CostModel(id) => format!("cost.models.{}", id.as_str()),
    }
}

/// Serializes the single-reveal token creation response.
pub fn token_creation_to_json(creation: &TokenCreation) -> Value {
    json!({
        "id": creation.metadata().id().as_str(),
        "owner": creation.metadata().owner().as_str(),
        "name": creation.metadata().name().as_str(),
        "token": creation.plaintext().expose(),
        "created_at_unix": creation.metadata().created_at_unix(),
    })
}

/// Serializes one masked downstream key listing.
pub fn downstream_keys_to_json(keys: &[DownstreamKeyView]) -> Value {
    let rows: Vec<Value> = keys
        .iter()
        .map(|key| {
            json!({
                "id": key.id().as_str(),
                "owner": key.owner().as_str(),
                "name": key.name(),
                "masked": key.masked(),
                "status": match key.status() {
                    ocp_kernel_accounts::TokenStatus::Active => "active",
                    ocp_kernel_accounts::TokenStatus::Revoked => "revoked",
                },
                "created_at_unix": key.created_at_unix(),
                "last_used_at_unix": key.last_used_at_unix(),
            })
        })
        .collect();
    json!({ "keys": rows })
}

/// Serializes upstream key rows without key material.
pub fn upstream_keys_to_json(keys: &[UpstreamKeyView]) -> Value {
    let rows: Vec<Value> = keys
        .iter()
        .map(|key| {
            json!({
                "id": key.id().as_str(),
                "enabled": key.enabled(),
                "created_at_unix": key.created_at_unix(),
            })
        })
        .collect();
    json!({ "keys": rows })
}

/// Serializes pool status entries per `docs/specs/core/05-admin-api.md`.
///
/// `last_error` is absent because the kernel key pool does not track error
/// classes yet; the field appears when the kernel grows that tracking.
pub fn pool_status_to_json(statuses: &[KeyStatus]) -> Value {
    let rows: Vec<Value> = statuses
        .iter()
        .map(|status| {
            json!({
                "id": status.key_id().as_str(),
                "state": match status.lifecycle() {
                    KeyLifecycle::Active => "active",
                    KeyLifecycle::Cooldown => "cooldown",
                    KeyLifecycle::Disabled => "disabled",
                },
                "sticky_sessions": status.sticky_sessions(),
                "meters": {
                    "rolling": meter_json(status.meters().rolling()),
                    "weekly": meter_json(status.meters().weekly()),
                    "monthly": meter_json(status.meters().monthly()),
                },
            })
        })
        .collect();
    json!({ "keys": rows })
}

fn meter_json(snapshot: Option<&MeterSnapshot>) -> Value {
    match snapshot {
        Some(snapshot) => json!({
            "status": match snapshot.status() {
                ocp_kernel_keypool::MeterStatus::Ok => "ok",
                ocp_kernel_keypool::MeterStatus::RateLimited => "rate-limited",
            },
            "percent": snapshot.percent(),
            "resets_at_unix": snapshot.resets_at_unix(),
        }),
        None => Value::Null,
    }
}
