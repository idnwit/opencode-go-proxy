//! Method-enforcement tests: admin routing must reject wrong methods with
//! 405 so read methods never fire mutations, per
//! `docs/specs/core/05-admin-api.md` method assignments.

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
fn get_on_mutation_paths_returns_405_and_mutates_nothing() {
    let service = service();
    // GET must never fire a mutation, per docs/specs/core/05-admin-api.md
    // method assignments.
    let cases = ["/admin/users/alice/disable", "/admin/users/alice/enable"];
    for path in cases {
        // `/disable` `/enable` are POST-only: GET must be rejected.
        let response = block_on(service.handle(get(path))).expect("handled");
        assert_eq!(response.status(), 405, "case={path}");
        assert_eq!(
            json_body(&response)["error"]["type"],
            "admin_method_not_allowed",
            "case={path}"
        );
    }
    // A GET-shaped revoke attempt is a DELETE-only path.
    let created = post_key(&service);
    let id = created;
    let response = block_on(service.handle(get(&format!("/admin/keys/{id}")))).expect("handled");
    assert_eq!(response.status(), 405, "revoke never fires on GET");
    // The key still exists: revocation did not happen.
    let keys = block_on(service.list_downstream_keys(&ocp_kernel_accounts::UserId::new("alice")))
        .expect("list");
    assert_eq!(keys.len(), 1, "key survives the rejected GET");

    // POST with a body on the add-key path is fine, but GET with a body must
    // not mutate either: the old body-sniffing heuristic is gone.
    let response = block_on(service.handle(request(
        AdminMethod::Get,
        "/admin/pool/keys",
        br#"{"key":"oc_sk_abcdefghijklmnop"}"#,
    )))
    .expect("handled");
    assert_eq!(
        response.status(),
        200,
        "GET pool keys is the list operation"
    );
    let keys = block_on(service.list_upstream_keys()).expect("list");
    assert!(keys.is_empty(), "GET with a body added no upstream key");
}

fn post_key(service: &crate::service::AdminService<ocp_storage_inmem::InMemoryStorage>) -> String {
    let created =
        block_on(service.handle(post("/admin/users/alice/keys", br#"{"name":"laptop"}"#)))
            .expect("handled");
    json_body(&created)["id"].as_str().expect("id").to_owned()
}

#[test]
fn put_quota_sets_and_clears_private_policy() {
    let service = service();
    // docs/specs/core/05-admin-api.md: PUT /admin/users/<id>/quota sets or
    // clears the member's private quota policy.
    let set = block_on(service.handle(put(
        "/admin/users/alice/quota",
        br#"{"policy":{"tokens.total":1000}}"#,
    )))
    .expect("handled");
    assert_eq!(set.status(), 200, "PUT sets the private policy");

    // The effective quota read stays available under GET on the same path.
    let read = block_on(service.handle(get("/admin/users/alice/quota"))).expect("handled");
    assert_eq!(read.status(), 200);
    assert_eq!(json_body(&read)["dimensions"]["tokens.total"], 1000);

    let cleared = block_on(service.handle(put("/admin/users/alice/quota", br#"{"policy":null}"#)))
        .expect("handled");
    assert_eq!(cleared.status(), 200, "PUT null clears the policy");
    let read = block_on(service.handle(get("/admin/users/alice/quota"))).expect("handled");
    assert_eq!(
        json_body(&read)["source_count"],
        0,
        "cleared policy no longer contributes"
    );

    // DELETE is not part of the quota path vocabulary.
    let response = block_on(service.handle(delete("/admin/users/alice/quota"))).expect("handled");
    assert_eq!(response.status(), 405, "case=delete-quota");
}

#[test]
fn bare_membership_add_remove_per_spec_paths() {
    let service = service();
    let created = block_on(service.handle(post(
        "/admin/teams",
        br#"{"name":"alpha","policy":{"tokens.total":100}}"#,
    )))
    .expect("handled");
    let team = json_body(&created)["id"].as_str().expect("id").to_owned();

    // docs/specs/core/05-admin-api.md: POST members/<user> adds bare, no body.
    let added = block_on(service.handle(post(&format!("/admin/teams/{team}/members/alice"), b"")))
        .expect("handled");
    assert_eq!(added.status(), 200, "bare POST adds the path-named user");
    let detail = block_on(service.handle(get(&format!("/admin/teams/{team}")))).expect("handled");
    assert_eq!(json_body(&detail)["member_count"], 1);

    // GET on the membership path is meaningless.
    let response = block_on(service.handle(get(&format!("/admin/teams/{team}/members/alice"))))
        .expect("handled");
    assert_eq!(response.status(), 405, "case=get-membership");

    let removed = block_on(service.handle(delete(&format!("/admin/teams/{team}/members/alice"))))
        .expect("handled");
    assert_eq!(removed.status(), 200);
    let detail = block_on(service.handle(get(&format!("/admin/teams/{team}")))).expect("handled");
    assert_eq!(json_body(&detail)["member_count"], 0);
}
