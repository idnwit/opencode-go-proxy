//! Admin wire routing: method plus path inside `/admin/` mapped to typed
//! operations.
//!
//! Routes enforce the methods of `docs/specs/core/05-admin-api.md`: a known
//! path reached with the wrong method fails with 405, so mutations never
//! fire on read methods like GET. Dates parse as exact `YYYY-MM-DD`;
//! everything malformed fails closed with 400.

use ocp_edge_api::{AdminMethod, AdminRequest, AdminResponse, DownstreamHeader};
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};
use serde_json::Value;

use crate::error::AdminError;
use crate::service::AdminService;
use crate::wire_directory as directory;
use crate::wire_ops::{
    add_upstream_key, create_user_key, effective_quota, get_private_policy, list_upstream_keys,
    list_user_keys, pool_response, revoke_downstream_key, set_private_policy, set_upstream_key,
    usage_response,
};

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
    let method = request.method();
    use AdminMethod as M;
    match segments.as_slice() {
        ["admin", "usage"] => {
            expect_method(method, &[M::Get])?;
            usage_response(service, query).await
        }
        ["admin", "pool"] => {
            expect_method(method, &[M::Get])?;
            pool_response(service)
        }
        ["admin", "pool", "keys"] => match method {
            M::Get => list_upstream_keys(service).await,
            M::Post => add_upstream_key(service, body).await,
            _ => Err(AdminError::MethodNotAllowed),
        },
        ["admin", "pool", "keys", id, "disable"] => {
            expect_method(method, &[M::Post])?;
            set_upstream_key(service, id, false).await
        }
        ["admin", "pool", "keys", id, "enable"] => {
            expect_method(method, &[M::Post])?;
            set_upstream_key(service, id, true).await
        }
        ["admin", "keys", id] => {
            expect_method(method, &[M::Delete])?;
            revoke_downstream_key(service, id).await
        }
        ["admin", "users", id, "keys"] => match method {
            M::Get => list_user_keys(service, id).await,
            M::Post => create_user_key(service, id, body).await,
            _ => Err(AdminError::MethodNotAllowed),
        },
        ["admin", "users", id, "policy"] => match method {
            M::Get => get_private_policy(service, id).await,
            M::Put => set_private_policy(service, id, body).await,
            _ => Err(AdminError::MethodNotAllowed),
        },
        // docs/specs/core/05-admin-api.md: `PUT /admin/users/<id>/quota` sets
        // or clears the member's private quota policy. The effective-quota
        // read stays available under GET.
        ["admin", "users", id, "quota"] => match method {
            M::Get => effective_quota(service, id).await,
            M::Put => set_private_policy(service, id, body).await,
            _ => Err(AdminError::MethodNotAllowed),
        },
        ["admin", "users", id, "disable"] => {
            expect_method(method, &[M::Post])?;
            directory::set_member_enabled(service, id, false).await
        }
        ["admin", "users", id, "enable"] => {
            expect_method(method, &[M::Post])?;
            directory::set_member_enabled(service, id, true).await
        }
        ["admin", "users"] => {
            expect_method(method, &[M::Get])?;
            directory::list_members(service).await
        }
        ["admin", "users", id] => {
            expect_method(method, &[M::Get])?;
            directory::member_detail(service, id).await
        }
        ["admin", "teams"] => match method {
            M::Get => directory::list_teams(service).await,
            M::Post => directory::create_team(service, body).await,
            _ => Err(AdminError::MethodNotAllowed),
        },
        ["admin", "teams", id] => match method {
            M::Get => directory::team_detail(service, id).await,
            M::Put => directory::replace_team(service, id, body).await,
            _ => Err(AdminError::MethodNotAllowed),
        },
        ["admin", "teams", id, "members"] => {
            expect_method(method, &[M::Post])?;
            directory::add_team_member(service, id, body).await
        }
        // docs/specs/core/05-admin-api.md: bare membership add/remove at
        // `members/<user>`; POST adds the path-named user without a body.
        ["admin", "teams", id, "members", user] => match method {
            M::Post => directory::add_team_member_bare(service, id, user).await,
            M::Delete => directory::remove_team_member(service, id, user).await,
            _ => Err(AdminError::MethodNotAllowed),
        },
        _ => Err(AdminError::NotFound("admin route")),
    }
}

/// Method enforcement: known paths reject wrong methods with 405 so a GET
/// can never trigger a mutation.
fn expect_method(method: AdminMethod, allowed: &[AdminMethod]) -> Result<(), AdminError> {
    if allowed.contains(&method) {
        Ok(())
    } else {
        Err(AdminError::MethodNotAllowed)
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
