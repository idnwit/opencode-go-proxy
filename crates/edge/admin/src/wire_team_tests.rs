//! Team lifecycle wire tests: creation, membership, replacement, and reads
//! over method-enforced routing.

use ocp_edge_api::{AdminHandler, AdminMethod, AdminRequest};
use serde_json::Value;

use crate::testsupport::{block_on, service};

fn request(method: AdminMethod, path: &str, body: &[u8]) -> AdminRequest {
    AdminRequest::new(method, path.to_owned(), vec![], body.to_vec())
}

fn get(path: &str) -> AdminRequest {
    request(AdminMethod::Get, path, b"")
}

fn post(path: &str, body: &[u8]) -> AdminRequest {
    request(AdminMethod::Post, path, body)
}

fn put(path: &str, body: &[u8]) -> AdminRequest {
    request(AdminMethod::Put, path, body)
}

fn delete(path: &str) -> AdminRequest {
    request(AdminMethod::Delete, path, b"")
}

fn json_body(response: &ocp_edge_api::AdminResponse) -> Value {
    serde_json::from_slice(response.body()).expect("response body is valid json")
}

#[test]
fn team_lifecycle_over_wire() {
    let service = service();
    let created = block_on(service.handle(post(
        "/admin/teams",
        br#"{"name":"alpha","policy":{"tokens.total":2000}}"#,
    )))
    .expect("handled");
    assert_eq!(created.status(), 201);
    let team = json_body(&created)["id"]
        .as_str()
        .expect("team id")
        .to_owned();

    let added = block_on(service.handle(post(
        &format!("/admin/teams/{team}/members"),
        br#"{"user":"alice"}"#,
    )))
    .expect("handled");
    assert_eq!(added.status(), 200);

    // Effective quota reflects team allocation through membership.
    let quota = block_on(service.handle(get("/admin/users/alice/quota"))).expect("handled");
    let body = json_body(&quota);
    assert_eq!(body["dimensions"]["tokens.total"], 2000);
    assert_eq!(body["source_count"], 1);

    let removed = block_on(service.handle(delete(&format!("/admin/teams/{team}/members/alice"))))
        .expect("handled");
    assert_eq!(removed.status(), 200);
    let quota = block_on(service.handle(get("/admin/users/alice/quota"))).expect("handled");
    assert_eq!(json_body(&quota)["source_count"], 0);
}

#[test]
fn team_listing_and_detail_read_members_and_counts() {
    let service = service();
    let created = block_on(service.handle(post(
        "/admin/teams",
        br#"{"name":"alpha","policy":{"tokens.total":100}}"#,
    )))
    .expect("handled");
    let team = json_body(&created)["id"]
        .as_str()
        .expect("team id")
        .to_owned();

    let empty = block_on(service.handle(get("/admin/teams"))).expect("handled");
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

    block_on(service.handle(post(
        &format!("/admin/teams/{team}/members"),
        br#"{"user":"alice"}"#,
    )))
    .expect("handled");

    let detail = block_on(service.handle(get(&format!("/admin/teams/{team}")))).expect("handled");
    assert_eq!(detail.status(), 200);
    let body = json_body(&detail);
    assert_eq!(body["member_count"], 1);
    assert_eq!(
        body["members"][0], "alice",
        "member id listed on team detail"
    );

    let listed = block_on(service.handle(get("/admin/teams"))).expect("handled");
    assert_eq!(
        json_body(&listed)["teams"][0]["member_count"],
        1,
        "listing reflects membership"
    );

    let missing = block_on(service.handle(get("/admin/teams/ghost"))).expect("handled");
    assert_eq!(missing.status(), 404);
}

#[test]
fn team_replacement_preserves_created_at() {
    let service = service();
    let created = block_on(service.handle(post(
        "/admin/teams",
        br#"{"name":"alpha","policy":{"tokens.total":100}}"#,
    )))
    .expect("handled");
    let team = json_body(&created)["id"]
        .as_str()
        .expect("team id")
        .to_owned();
    let before = block_on(service.handle(get(&format!("/admin/teams/{team}")))).expect("handled");
    let created_at = json_body(&before)["created_at_unix"]
        .as_u64()
        .expect("timestamp");

    let replaced = block_on(service.handle(put(
        &format!("/admin/teams/{team}"),
        br#"{"name":"beta","policy":{"tokens.total":200}}"#,
    )))
    .expect("handled");
    assert_eq!(replaced.status(), 200);

    let after = block_on(service.handle(get(&format!("/admin/teams/{team}")))).expect("handled");
    let body = json_body(&after);
    assert_eq!(body["name"], "beta", "replacement applies");
    assert_eq!(body["policy"]["tokens.total"], 200);
    assert_eq!(
        body["created_at_unix"].as_u64(),
        Some(created_at),
        "creation time survives replacement"
    );
}
