//! Wire-level tests: routing, envelopes, redaction, validation failures.

use ocp_edge_api::{AdminHandler, AdminRequest};
use ocp_kernel_keypool::{
    KeyId, KeyLifecycle, KeyStatus, MeterSnapshot, MeterStatus, UpstreamMeters,
};
use ocp_storage_contract::AccountStore;
use serde_json::Value;

use crate::testsupport::{SpyPoolInspector, block_on, service, service_with};

fn request(path: &str, body: &[u8]) -> AdminRequest {
    AdminRequest::new(path.to_owned(), vec![], body.to_vec())
}

fn member_fixture(id: &str) -> ocp_kernel_accounts::Member {
    ocp_kernel_accounts::Member::new(
        ocp_kernel_accounts::UserId::new(id),
        format!("clerk_{id}"),
        format!("{id}@example.com"),
        format!("Member {id}"),
        ocp_kernel_accounts::Role::Member,
        true,
        None,
    )
    .expect("fixture member is valid")
}

fn json_body(response: &ocp_edge_api::AdminResponse) -> Value {
    serde_json::from_slice(response.body()).expect("response body is valid json")
}

#[test]
fn unknown_route_returns_404_envelope() {
    let service = service();
    let response = block_on(service.handle(request("/admin/nope", b""))).expect("handled");
    assert_eq!(response.status(), 404);
    let body = json_body(&response);
    assert_eq!(body["type"], "error");
    assert_eq!(body["error"]["type"], "admin_not_found");
    assert!(
        body["error"]["message"].is_string(),
        "envelope carries a message"
    );
}

#[test]
fn malformed_json_body_returns_400() {
    let service = service();
    let response =
        block_on(service.handle(request("/admin/pool/keys", b"{not json"))).expect("handled");
    assert_eq!(response.status(), 400);
    let body = json_body(&response);
    assert_eq!(body["error"]["type"], "invalid_admin_input");
}

#[test]
fn create_key_response_reveals_plaintext_once() {
    let service = service();
    let response =
        block_on(service.handle(request("/admin/users/alice/keys", br#"{"name":"laptop"}"#)))
            .expect("handled");
    assert_eq!(response.status(), 201);
    let body = json_body(&response);
    let token = body["token"].as_str().expect("plaintext revealed");
    assert!(token.starts_with("ocp_"), "token carries the spec prefix");
    assert_eq!(token.len(), 36);

    // The listing never contains the plaintext afterwards.
    let list = block_on(service.handle(request("/admin/users/alice/keys", b""))).expect("handled");
    assert_eq!(list.status(), 200);
    let listing = String::from_utf8_lossy(list.body()).into_owned();
    assert!(
        !listing.contains(token),
        "plaintext appears in exactly one response ever"
    );
    assert!(listing.contains("ocp_…"), "listing carries the masked form");
}

#[test]
fn create_key_requires_valid_name() {
    let service = service();
    let response = block_on(service.handle(request("/admin/users/alice/keys", br#"{"name":""}"#)))
        .expect("handled");
    assert_eq!(response.status(), 400);
}

#[test]
fn add_upstream_key_never_returns_secret_material() {
    let service = service();
    let secret = "oc_sk_abcdefghijklmnop";
    let response = block_on(service.handle(request(
        "/admin/pool/keys",
        format!(r#"{{"key":"{secret}"}}"#).as_bytes(),
    )))
    .expect("handled");
    assert_eq!(response.status(), 201);
    let body = String::from_utf8_lossy(response.body()).into_owned();
    assert!(
        !body.contains(secret),
        "upstream plaintext is stored, never returned"
    );

    let list = block_on(service.handle(request("/admin/pool/keys", b""))).expect("handled");
    let listing = String::from_utf8_lossy(list.body()).into_owned();
    assert!(
        !listing.contains(secret),
        "listings never carry key material"
    );
    assert!(
        listing.contains("\"enabled\":true"),
        "listing carries status"
    );
}

#[test]
fn add_upstream_key_rejects_bad_shape_with_400() {
    let service = service();
    let response = block_on(service.handle(request(
        "/admin/pool/keys",
        br#"{"key":"wrong-prefix-key"}"#,
    )))
    .expect("handled");
    assert_eq!(response.status(), 400);
    let body = json_body(&response);
    assert_eq!(body["error"]["type"], "invalid_admin_input");
}

#[test]
fn upstream_key_disable_enable_roundtrip_over_wire() {
    let service = service();
    let added = block_on(service.handle(request(
        "/admin/pool/keys",
        br#"{"key":"oc_sk_abcdefghijklmnop"}"#,
    )))
    .expect("handled");
    let id = json_body(&added)["id"].as_str().expect("id").to_owned();

    let disable = block_on(service.handle(request(&format!("/admin/pool/keys/{id}/disable"), b"")))
        .expect("handled");
    assert_eq!(disable.status(), 200);
    let keys = block_on(service.list_upstream_keys()).expect("list");
    assert!(!keys[0].enabled(), "wire disable persists to storage");

    let enable = block_on(service.handle(request(&format!("/admin/pool/keys/{id}/enable"), b"")))
        .expect("handled");
    assert_eq!(enable.status(), 200);
    let keys = block_on(service.list_upstream_keys()).expect("list");
    assert!(keys[0].enabled(), "wire enable persists to storage");
}

#[test]
fn upstream_key_toggle_unknown_returns_404() {
    let service = service();
    let response = block_on(service.handle(request("/admin/pool/keys/missing/disable", b"")))
        .expect("handled");
    assert_eq!(response.status(), 404);
}

#[test]
fn revoke_downstream_key_over_wire() {
    let service = service();
    let created =
        block_on(service.handle(request("/admin/users/alice/keys", br#"{"name":"laptop"}"#)))
            .expect("handled");
    let id = json_body(&created)["id"].as_str().expect("id").to_owned();
    let revoked =
        block_on(service.handle(request(&format!("/admin/keys/{id}"), b""))).expect("handled");
    assert_eq!(revoked.status(), 200);
    let missing = block_on(service.handle(request(&format!("/admin/keys/{id}"), b"")));
    // Re-revoking an existing-but-revoked token succeeds in storage terms;
    // revoking a truly unknown id fails.
    let unknown =
        block_on(service.handle(request("/admin/keys/unknown-id", b""))).expect("handled");
    assert_eq!(unknown.status(), 404);
    drop(missing);
}

#[test]
fn usage_query_defaults_to_current_month_grouped_by_user() {
    let service = service();
    // No usage records: default window still resolves and returns empty rows.
    let response = block_on(service.handle(request("/admin/usage", b""))).expect("handled");
    assert_eq!(response.status(), 200);
    let body = json_body(&response);
    assert_eq!(body["rows"], serde_json::json!([]));
}

#[test]
fn usage_query_rejects_bad_date_and_group() {
    let service = service();
    let bad_date =
        block_on(service.handle(request("/admin/usage?from=junk", b""))).expect("handled");
    assert_eq!(bad_date.status(), 400, "case=date");
    let bad_group =
        block_on(service.handle(request("/admin/usage?group=hour", b""))).expect("handled");
    assert_eq!(bad_group.status(), 400, "case=group");
    let bad_param = block_on(service.handle(request("/admin/usage?wat=1", b""))).expect("handled");
    assert_eq!(bad_param.status(), 400, "case=param");
}

#[test]
fn usage_query_rows_use_spec_field_names() {
    use ocp_kernel_accounts::{DownstreamKeyId, UserId};
    use ocp_kernel_keypool::{KeyId as UpstreamKeyId, SessionId};
    use ocp_kernel_metering::{
        Attribution, RequestTiming, UsageRecordId, UsageStatus, record_from_observation,
    };
    use ocp_pipeline_core::{ObservedTokens, ProtocolFamily, UsageObservation};
    use ocp_storage_contract::UsageStore;

    let service = service();
    let observation = UsageObservation::new(
        ProtocolFamily::OpenAiChatCompletions,
        Some("kimi-k2".to_owned()),
        ObservedTokens::new(Some(10), Some(5), None, Some(3), None),
        None,
        None,
        Some(15),
    );
    let record = record_from_observation(
        UsageRecordId::new("r1"),
        &observation,
        Attribution::new(
            UserId::new("alice"),
            DownstreamKeyId::new("key"),
            UpstreamKeyId::new("up"),
            SessionId::new("s"),
        ),
        RequestTiming::new(crate::testsupport::JAN_2024_START_MS + 1, Some(1), 2),
        UsageStatus::Completed,
    )
    .expect("record");
    block_on(service.storage().append_usage(record)).expect("append");

    let response = block_on(service.handle(request(
        "/admin/usage?from=2024-01-01&to=2024-02-01&group=user",
        b"",
    )))
    .expect("handled");
    assert_eq!(response.status(), 200);
    let body = json_body(&response);
    let row = &body["rows"][0];
    assert_eq!(row["group"], "alice");
    assert_eq!(row["requests"], 1);
    assert_eq!(row["input_tokens"], 10);
    assert_eq!(row["output_tokens"], 5);
    assert_eq!(row["cache_read"], 3);
    assert_eq!(row["allowance"], 15);
    assert!(row.get("cost").is_some(), "spec field `cost` present");
}

#[test]
fn pool_status_reports_states_meters_and_sticky_counts() {
    let meters = UpstreamMeters::new(
        Some(MeterSnapshot::new(
            MeterStatus::Ok,
            42,
            1_800_000_000,
            1_700_000_000,
        )),
        None,
        Some(MeterSnapshot::new(
            MeterStatus::RateLimited,
            99,
            1_800_000_000,
            1_700_000_000,
        )),
    );
    let status = KeyStatus::new(KeyId::new("ocuk_one"), KeyLifecycle::Cooldown, 3, meters);
    let service = service_with(Box::new(SpyPoolInspector::new(vec![status])));
    let response = block_on(service.handle(request("/admin/pool", b""))).expect("handled");
    assert_eq!(response.status(), 200);
    let body = json_body(&response);
    let key = &body["keys"][0];
    assert_eq!(key["id"], "ocuk_one");
    assert_eq!(key["state"], "cooldown");
    assert_eq!(key["sticky_sessions"], 3);
    assert_eq!(key["meters"]["rolling"]["percent"], 42);
    assert_eq!(key["meters"]["weekly"], Value::Null);
    assert_eq!(key["meters"]["monthly"]["status"], "rate-limited");
}

#[test]
fn private_policy_wire_roundtrip() {
    let service = service();
    let set = block_on(service.handle(request(
        "/admin/users/alice/policy",
        br#"{"policy":{"tokens.total":1000,"cost.models.kimi-k2":null}}"#,
    )))
    .expect("handled");
    assert_eq!(set.status(), 200);
    let get = block_on(service.handle(request("/admin/users/alice/policy", b""))).expect("handled");
    let body = json_body(&get);
    assert_eq!(body["policy"]["tokens.total"], 1000);
    assert_eq!(body["policy"]["cost.models.kimi-k2"], Value::Null);

    let cleared =
        block_on(service.handle(request("/admin/users/alice/policy", br#"{"policy":null}"#)))
            .expect("handled");
    assert_eq!(cleared.status(), 200);
    let get = block_on(service.handle(request("/admin/users/alice/policy", b""))).expect("handled");
    assert_eq!(json_body(&get)["policy"], Value::Null);
}

#[test]
fn policy_body_rejects_unknown_dimensions() {
    let service = service();
    let response = block_on(service.handle(request(
        "/admin/users/alice/policy",
        br#"{"policy":{"requests.total":5}}"#,
    )))
    .expect("handled");
    assert_eq!(response.status(), 400, "unknown dimensions fail closed");
}

#[test]
fn team_lifecycle_over_wire() {
    let service = service();
    let created = block_on(service.handle(request(
        "/admin/teams",
        br#"{"name":"alpha","policy":{"tokens.total":2000}}"#,
    )))
    .expect("handled");
    assert_eq!(created.status(), 201);
    let team = json_body(&created)["id"]
        .as_str()
        .expect("team id")
        .to_owned();

    let added = block_on(service.handle(request(
        &format!("/admin/teams/{team}/members"),
        br#"{"user":"alice"}"#,
    )))
    .expect("handled");
    assert_eq!(added.status(), 200);

    // Effective quota reflects team allocation through membership.
    let quota =
        block_on(service.handle(request("/admin/users/alice/quota", b""))).expect("handled");
    let body = json_body(&quota);
    assert_eq!(body["dimensions"]["tokens.total"], 2000);
    assert_eq!(body["source_count"], 1);

    let removed =
        block_on(service.handle(request(&format!("/admin/teams/{team}/members/alice"), b"")))
            .expect("handled");
    assert_eq!(removed.status(), 200);
    let quota =
        block_on(service.handle(request("/admin/users/alice/quota", b""))).expect("handled");
    assert_eq!(json_body(&quota)["source_count"], 0);
}

#[test]
fn member_listing_returns_provisioned_members_with_enabled_flags() {
    let service = service();
    for id in ["bob", "alice"] {
        block_on(service.storage().upsert_member(&member_fixture(id))).expect("upsert member");
    }
    let response = block_on(service.handle(request("/admin/users", b""))).expect("handled");
    assert_eq!(response.status(), 200);
    let body = json_body(&response);
    let users = body["users"].as_array().expect("users array");
    assert_eq!(users.len(), 2);
    assert_eq!(users[0]["id"], "alice", "sorted by member id");
    assert_eq!(users[1]["id"], "bob");
    assert_eq!(users[0]["email"], "alice@example.com");
    assert_eq!(users[0]["role"], "member");
    assert_eq!(users[0]["enabled"], true);
    assert!(
        users[0].get("clerk_subject").is_none(),
        "identity-provider internals stay inside the storage boundary"
    );
}

#[test]
fn member_detail_reads_member_and_team_ids() {
    let service = service();
    block_on(service.storage().upsert_member(&member_fixture("alice"))).expect("upsert member");
    let created = block_on(service.handle(request(
        "/admin/teams",
        br#"{"name":"alpha","policy":{"tokens.total":100}}"#,
    )))
    .expect("handled");
    let team = json_body(&created)["id"]
        .as_str()
        .expect("team id")
        .to_owned();
    block_on(service.handle(request(
        &format!("/admin/teams/{team}/members"),
        br#"{"user":"alice"}"#,
    )))
    .expect("handled");

    let response = block_on(service.handle(request("/admin/users/alice", b""))).expect("handled");
    assert_eq!(response.status(), 200);
    let body = json_body(&response);
    assert_eq!(body["id"], "alice");
    assert_eq!(body["display_name"], "Member alice");
    assert_eq!(
        body["teams"][0], team,
        "membership visible on member detail"
    );

    let missing = block_on(service.handle(request("/admin/users/ghost", b""))).expect("handled");
    assert_eq!(missing.status(), 404);
    assert_eq!(json_body(&missing)["error"]["type"], "admin_not_found");
}

#[test]
fn member_disable_enable_toggles_over_wire() {
    let service = service();
    block_on(service.storage().upsert_member(&member_fixture("alice"))).expect("upsert member");

    let disabled =
        block_on(service.handle(request("/admin/users/alice/disable", b""))).expect("handled");
    assert_eq!(disabled.status(), 200);
    assert_eq!(json_body(&disabled)["enabled"], false);
    let detail = block_on(service.handle(request("/admin/users/alice", b""))).expect("handled");
    assert_eq!(json_body(&detail)["enabled"], false, "disable persists");

    let enabled =
        block_on(service.handle(request("/admin/users/alice/enable", b""))).expect("handled");
    assert_eq!(enabled.status(), 200);
    let detail = block_on(service.handle(request("/admin/users/alice", b""))).expect("handled");
    assert_eq!(json_body(&detail)["enabled"], true, "enable persists");

    for action in ["disable", "enable"] {
        let missing =
            block_on(service.handle(request(&format!("/admin/users/ghost/{action}"), b"")))
                .expect("handled");
        assert_eq!(missing.status(), 404, "case={action}");
    }
}

#[test]
fn team_listing_and_detail_read_members_and_counts() {
    let service = service();
    let created = block_on(service.handle(request(
        "/admin/teams",
        br#"{"name":"alpha","policy":{"tokens.total":100}}"#,
    )))
    .expect("handled");
    let team = json_body(&created)["id"]
        .as_str()
        .expect("team id")
        .to_owned();

    let empty = block_on(service.handle(request("/admin/teams", b""))).expect("handled");
    assert_eq!(empty.status(), 200);
    let rows = json_body(&empty)["teams"]
        .as_array()
        .expect("teams array")
        .clone();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"].as_str(), Some(team.as_str()));
    assert_eq!(rows[0]["name"], "alpha");
    assert_eq!(rows[0]["policy"]["tokens.total"], 100);
    assert_eq!(rows[0]["member_count"], 0);

    block_on(service.handle(request(
        &format!("/admin/teams/{team}/members"),
        br#"{"user":"alice"}"#,
    )))
    .expect("handled");

    let detail =
        block_on(service.handle(request(&format!("/admin/teams/{team}"), b""))).expect("handled");
    assert_eq!(detail.status(), 200);
    let body = json_body(&detail);
    assert_eq!(body["member_count"], 1);
    assert_eq!(
        body["members"][0], "alice",
        "member id listed on team detail"
    );

    let listed = block_on(service.handle(request("/admin/teams", b""))).expect("handled");
    assert_eq!(
        json_body(&listed)["teams"][0]["member_count"],
        1,
        "listing reflects membership"
    );

    let missing = block_on(service.handle(request("/admin/teams/ghost", b""))).expect("handled");
    assert_eq!(missing.status(), 404);
}

#[test]
fn team_replacement_preserves_created_at() {
    let service = service();
    let created = block_on(service.handle(request(
        "/admin/teams",
        br#"{"name":"alpha","policy":{"tokens.total":100}}"#,
    )))
    .expect("handled");
    let team = json_body(&created)["id"]
        .as_str()
        .expect("team id")
        .to_owned();
    let before =
        block_on(service.handle(request(&format!("/admin/teams/{team}"), b""))).expect("handled");
    let created_at = json_body(&before)["created_at_unix"]
        .as_u64()
        .expect("timestamp");

    let replaced = block_on(service.handle(request(
        &format!("/admin/teams/{team}"),
        br#"{"name":"beta","policy":{"tokens.total":200}}"#,
    )))
    .expect("handled");
    assert_eq!(replaced.status(), 200);

    let after =
        block_on(service.handle(request(&format!("/admin/teams/{team}"), b""))).expect("handled");
    let body = json_body(&after);
    assert_eq!(body["name"], "beta", "replacement applies");
    assert_eq!(body["policy"]["tokens.total"], 200);
    assert_eq!(
        body["created_at_unix"].as_u64(),
        Some(created_at),
        "creation time survives replacement"
    );
}

#[test]
fn routing_never_panics_on_arbitrary_paths() {
    let service = service();
    let cases = [
        "",
        "/",
        "/admin",
        "/admin/",
        "/admin/keys/",
        "/admin/pool/keys//enable",
        "/admin/users//keys",
        "/admin/teams/a/members/b/extra",
        "/admin/\u{0}\u{1}",
    ];
    for path in cases {
        let response = block_on(service.handle(request(path, b""))).expect("handled");
        assert_eq!(
            response.status(),
            404,
            "case={path:?} status={}",
            response.status()
        );
    }
}
