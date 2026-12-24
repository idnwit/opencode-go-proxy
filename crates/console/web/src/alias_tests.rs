//! Alias admin page structure and mutation-flow tests over the harness.

use axum::http::StatusCode;
use tower::ServiceExt;

use ocp_console_usecases::{NullPoolRuntime, PoolRuntime};
use ocp_kernel_keypool::{KeyId, KeyPoolError, KeyStatus, UnixSeconds, UpstreamMeters};
use ocp_storage_contract::{
    AliasAuditEntry, AliasChange, AliasStore, AliasTarget, KeyPoolStore, StoredAlias,
    StoredUpstreamKey, UpstreamKeySecret,
};
use ocp_upstream_contract::PricedModel;

use crate::testsupport::{
    VerdictKind, authed, authed_post, body_string, harness_with_pool_runtime, harness_with_storage,
};

async fn seeded() -> (axum::Router, ocp_storage_inmem::InMemoryStorage) {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    let alias = StoredAlias::new(
        "fast",
        vec![AliasTarget::new("opencode-go", "kimi-k3", 70).expect("target")],
        1,
        2,
    )
    .expect("alias");
    let audit = AliasAuditEntry::new(
        "seed-audit",
        "fast",
        "seed",
        vec![],
        alias.targets().to_vec(),
        2,
    )
    .expect("audit");
    storage
        .apply_alias_change(AliasChange::Create(alias), audit)
        .await
        .expect("seed alias");
    (router, storage)
}

#[tokio::test]
async fn alias_pages_render_list_detail_and_create_modal() {
    let (router, _) = seeded().await;

    let response = router
        .clone()
        .oneshot(authed("/admin/aliases"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=list-renders");
    let body = body_string(response).await;
    for (needle, case) in [
        (
            "<h1 class=\"fe-pagehead__title\">Model aliases</h1>",
            "title",
        ),
        (
            "href=\"/admin/aliases\" aria-current=\"page\"",
            "nav active",
        ),
        ("Aliases", "kpi aliases"),
        ("Sessions pinned", "kpi pinned"),
        ("opencode-go · kimi-k3 · 70", "target pill"),
        ("hx-get=\"/admin/aliases?create=1\"", "create action"),
        ("id=\"alias-dialog\"", "modal root"),
        ("Only aliases are callable downstream", "table note"),
    ] {
        assert!(body.contains(needle), "case={case}");
    }

    let response = router
        .clone()
        .oneshot(authed("/admin/aliases/fast"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=detail-renders");
    let body = body_string(response).await;
    for (needle, case) in [
        ("fast", "alias id"),
        ("Targets", "targets panel"),
        ("Add target", "add panel"),
        ("Audit", "audit panel"),
        ("kimi-k3", "target model"),
        ("Delete alias", "delete action"),
        (
            "hx-get=\"/admin/aliases/fast/target-form\"",
            "provider change",
        ),
    ] {
        assert!(body.contains(needle), "case={case}");
    }

    let response = router
        .oneshot(authed("/admin/aliases?create=1"))
        .await
        .expect("response");
    let body = body_string(response).await;
    assert!(
        body.contains("hx-post=\"/admin/aliases\""),
        "case=create form"
    );
    assert!(body.contains("Alias id"), "case=id field");
}

struct CatalogShadowRuntime {
    inner: NullPoolRuntime,
}

impl PoolRuntime for CatalogShadowRuntime {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        self.inner.statuses(now)
    }
    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.inner.set_enabled(key, enabled)
    }
    fn set_free_models_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.inner.set_free_models_enabled(key, enabled)
    }
    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.inner.add_key(key)
    }
    fn remove_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.inner.remove_key(key)
    }
    fn priced_models(&self, _key: &KeyId) -> Vec<PricedModel> {
        vec![PricedModel::new("catalog-shadowed".to_owned(), None, None)]
    }
    fn update_meters(&self, key: &KeyId, meters: UpstreamMeters) {
        self.inner.update_meters(key, meters);
    }
}

#[tokio::test]
async fn alias_shadow_confirmation_is_bound_to_the_displayed_id() {
    let storage = ocp_storage_inmem::InMemoryStorage::new();
    storage
        .upsert_upstream_key(&StoredUpstreamKey::new(
            KeyId::new("key-1"),
            UpstreamKeySecret::new("secret".to_owned()),
            true,
            1,
        ))
        .await
        .expect("seed key");
    let router = harness_with_pool_runtime(
        VerdictKind::Admin,
        storage.clone(),
        Box::new(CatalogShadowRuntime {
            inner: NullPoolRuntime,
        }),
    )
    .await;

    let response = router
        .clone()
        .oneshot(authed_post("/admin/aliases", "alias=catalog-shadowed"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=confirmation shown");
    let body = body_string(response).await;
    assert!(
        body.contains("Create anyway"),
        "case=shadowed id requires confirmation"
    );
    assert!(
        body.contains(r#"name="confirm" value="catalog-shadowed""#),
        "case=rendered confirmation carries the displayed id: {body}"
    );

    let response = router
        .clone()
        .oneshot(authed_post(
            "/admin/aliases",
            "alias=catalog-shadowed&confirm=yes",
        ))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "case=generic confirmation is not accepted"
    );
    assert!(
        storage
            .find_alias("catalog-shadowed")
            .await
            .unwrap()
            .is_none(),
        "case=generic confirmation must not create"
    );

    let response = router
        .oneshot(authed_post(
            "/admin/aliases",
            "alias=catalog-shadowed&confirm=catalog-shadowed",
        ))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "case=id-bound confirmation accepted"
    );
    assert!(
        storage
            .find_alias("catalog-shadowed")
            .await
            .unwrap()
            .is_some(),
        "case=confirmed id created"
    );
}

#[tokio::test]
async fn alias_create_draft_and_target_validation_flow() {
    let (router, storage) = seeded().await;
    let response = router
        .clone()
        .oneshot(authed_post("/admin/aliases", "alias=smart"))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "case=plain form redirects"
    );
    let draft = storage.find_alias("smart").await.unwrap().expect("created");
    assert!(draft.is_draft(), "case=created-as-draft");

    let response = router
        .clone()
        .oneshot(authed_post(
            "/admin/aliases/smart/targets",
            "provider=opencode-go&model=kimi-k3&weight=50",
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=error re-renders");
    let body = body_string(response).await;
    assert!(body.contains("Invalid target"), "case=inline target error");

    let response = router
        .oneshot(authed_post("/admin/aliases/fast/delete", ""))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "case=delete redirects"
    );
    assert!(storage.find_alias("fast").await.unwrap().is_none());
}

#[tokio::test]
async fn alias_weight_and_remove_round_trip() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    let alias = StoredAlias::new(
        "fast",
        vec![
            AliasTarget::new("opencode-go", "kimi-k3", 70).expect("target"),
            AliasTarget::new("deepseek", "deepseek-flash", 30).expect("target"),
        ],
        1,
        2,
    )
    .expect("alias");
    let audit = AliasAuditEntry::new(
        "seed-audit",
        "fast",
        "seed",
        vec![],
        alias.targets().to_vec(),
        2,
    )
    .expect("audit");
    storage
        .apply_alias_change(AliasChange::Create(alias), audit)
        .await
        .expect("seed alias");

    let weighted = router
        .clone()
        .oneshot(authed_post(
            "/admin/aliases/fast/targets/weight",
            "provider=opencode-go&model=kimi-k3&weight=55",
        ))
        .await
        .expect("weight response");
    assert_eq!(
        weighted.status(),
        StatusCode::SEE_OTHER,
        "case=weight saved"
    );
    let stored = storage.find_alias("fast").await.unwrap().unwrap();
    let target = stored
        .targets()
        .iter()
        .find(|target| target.provider() == "opencode-go")
        .expect("target");
    assert_eq!(target.weight(), 55, "case=weight persisted");
    assert!(target.native_stop(), "case=native stop starts on");

    let switched = router
        .clone()
        .oneshot(authed_post(
            "/admin/aliases/fast/targets/native-stop",
            "provider=opencode-go&model=kimi-k3&native_stop=false",
        ))
        .await
        .expect("native-stop response");
    assert_eq!(switched.status(), StatusCode::SEE_OTHER);
    let stored = storage.find_alias("fast").await.unwrap().unwrap();
    let target = stored
        .targets()
        .iter()
        .find(|target| target.provider() == "opencode-go")
        .expect("target");
    assert!(!target.native_stop(), "case=native stop persisted");
    assert_eq!(target.weight(), 55, "case=weight kept");

    let removed = router
        .oneshot(authed_post(
            "/admin/aliases/fast/targets/remove",
            "provider=deepseek&model=deepseek-flash",
        ))
        .await
        .expect("remove response");
    assert_eq!(
        removed.status(),
        StatusCode::SEE_OTHER,
        "case=target removed"
    );
    let stored = storage.find_alias("fast").await.unwrap().unwrap();
    assert_eq!(stored.targets().len(), 1, "case=one target left");
    assert_eq!(
        storage.list_alias_audit("fast").await.unwrap().len(),
        4,
        "case=seed plus weight plus native stop plus remove audited"
    );
}

#[tokio::test]
async fn alias_enable_disable_round_trip() {
    let (router, storage) = seeded().await;

    // A plain form post flips the flag, audits the change, and redirects.
    let response = router
        .clone()
        .oneshot(authed_post("/admin/aliases/fast/enabled", "enabled=false"))
        .await
        .expect("disable response");
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "case=plain form redirects"
    );
    assert!(
        !storage.find_alias("fast").await.unwrap().unwrap().enabled(),
        "case=disabled persisted"
    );
    assert_eq!(
        storage.list_alias_audit("fast").await.unwrap().len(),
        2,
        "case=flip audited"
    );

    // An htmx post from the list page re-renders the list fragment.
    let htmx_list = axum::http::Request::builder()
        .method("POST")
        .uri("/admin/aliases/fast/enabled")
        .header("cookie", "session=fake-test-token")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("hx-request", "true")
        .header("hx-current-url", "/admin/aliases")
        .body(axum::body::Body::from("enabled=true"))
        .expect("request");
    let response = router
        .clone()
        .oneshot(htmx_list)
        .await
        .expect("htmx list response");
    assert_eq!(response.status(), StatusCode::OK, "case=list fragment");
    let body = body_string(response).await;
    assert!(body.contains("fast"), "case=list shows alias");
    assert!(
        body.contains("Model aliases") && !body.contains("Add target"),
        "case=list not detail"
    );
    assert!(
        storage.find_alias("fast").await.unwrap().unwrap().enabled(),
        "case=re-enabled persisted"
    );

    // An htmx post from the detail page re-renders the detail fragment.
    let htmx_detail = axum::http::Request::builder()
        .method("POST")
        .uri("/admin/aliases/fast/enabled")
        .header("cookie", "session=fake-test-token")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("hx-request", "true")
        .header("hx-current-url", "/admin/aliases/fast")
        .body(axum::body::Body::from("enabled=false"))
        .expect("request");
    let response = router
        .clone()
        .oneshot(htmx_detail)
        .await
        .expect("htmx detail response");
    assert_eq!(response.status(), StatusCode::OK, "case=detail fragment");
    let body = body_string(response).await;
    assert!(
        body.contains("Add target") && !body.contains("Model aliases"),
        "case=detail fragment rendered"
    );

    // A no-op flip succeeds without another audit row or version bump.
    let before = storage.find_alias("fast").await.unwrap().unwrap();
    let response = router
        .oneshot(authed_post("/admin/aliases/fast/enabled", "enabled=false"))
        .await
        .expect("noop response");
    assert_eq!(response.status(), StatusCode::SEE_OTHER, "case=noop ok");
    let after = storage.find_alias("fast").await.unwrap().unwrap();
    assert_eq!(
        after.updated_at_unix(),
        before.updated_at_unix(),
        "case=noop keeps version"
    );
    assert_eq!(
        storage.list_alias_audit("fast").await.unwrap().len(),
        4,
        "case=noop not audited"
    );
}

#[tokio::test]
async fn alias_ids_are_percent_encoded_as_one_path_segment() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    let ids = ["q?x", "hash#x", "pct%x", "quote\"x"];
    for id in ids {
        let alias = StoredAlias::new(
            id,
            vec![AliasTarget::new("p", "m", 1).expect("target")],
            1,
            2,
        )
        .expect("alias");
        let audit = AliasAuditEntry::new(
            format!("seed-{id}"),
            id,
            "seed",
            vec![],
            alias.targets().to_vec(),
            2,
        )
        .expect("audit");
        storage
            .apply_alias_change(AliasChange::Create(alias), audit)
            .await
            .expect("seed alias");
    }

    let response = router
        .clone()
        .oneshot(authed("/admin/aliases"))
        .await
        .expect("list response");
    let body = body_string(response).await;
    for id in ids {
        let encoded = crate::url_encode(id);
        assert!(
            body.contains(&format!("/admin/aliases/{encoded}/delete")),
            "case=encoded delete path for {id:?}"
        );
        assert!(
            !body.contains(&format!("/admin/aliases/{id}/delete")),
            "case=raw id never enters a path for {id:?}"
        );
    }

    let detail = router
        .clone()
        .oneshot(authed(&format!(
            "/admin/aliases/{}",
            crate::url_encode("q?x")
        )))
        .await
        .expect("detail response");
    assert_eq!(
        detail.status(),
        StatusCode::OK,
        "case=encoded detail route decodes"
    );
    let detail_body = body_string(detail).await;
    for (needle, case) in [
        ("/admin/aliases/q%3Fx/targets\"", "add-target post"),
        ("/admin/aliases/q%3Fx/target-form", "provider change"),
        ("/admin/aliases/q%3Fx/targets/weight", "weight form"),
        ("/admin/aliases/q%3Fx/delete", "delete action"),
    ] {
        assert!(detail_body.contains(needle), "case={case}");
    }

    // Redirect locations encode the same segment.
    let created = router
        .oneshot(authed_post("/admin/aliases", "alias=r%3Fd"))
        .await
        .expect("create response");
    assert_eq!(created.status(), StatusCode::SEE_OTHER, "case=created");
    assert_eq!(
        created
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok()),
        Some("/admin/aliases/r%3Fd"),
        "case=redirect encoded"
    );
}

#[tokio::test]
async fn alias_named_new_is_reachable_as_detail() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    let alias = StoredAlias::new(
        "new",
        vec![AliasTarget::new("p", "m", 1).expect("target")],
        1,
        2,
    )
    .expect("alias");
    let audit = AliasAuditEntry::new(
        "seed-new",
        "new",
        "seed",
        vec![],
        alias.targets().to_vec(),
        2,
    )
    .expect("audit");
    storage
        .apply_alias_change(AliasChange::Create(alias), audit)
        .await
        .expect("seed alias");

    let response = router
        .clone()
        .oneshot(authed("/admin/aliases/new"))
        .await
        .expect("detail response");
    assert_eq!(response.status(), StatusCode::OK, "case=detail renders");
    let body = body_string(response).await;
    assert!(
        body.contains("/admin/aliases/new/targets"),
        "case=detail add-target form"
    );
    assert!(body.contains("Delete alias"), "case=detail header");
    assert!(
        !body.contains("hx-post=\"/admin/aliases\""),
        "case=not the create modal"
    );

    let modal = router
        .oneshot(authed("/admin/aliases?create=1"))
        .await
        .expect("modal response");
    let modal = body_string(modal).await;
    assert!(
        modal.contains("hx-post=\"/admin/aliases\""),
        "case=query route still opens the modal"
    );
}

#[tokio::test]
async fn alias_pages_are_admin_only() {
    let (router, _) = harness_with_storage(VerdictKind::Member).await;
    let response = router
        .oneshot(authed("/admin/aliases"))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "case=member denied"
    );
}

#[tokio::test]
async fn enabled_flip_from_an_absolute_detail_url_rerenders_the_detail() {
    // Browsers always send `HX-Current-URL` as an absolute URL.
    let (router, _storage) = seeded().await;
    let post_from = |url: &'static str| {
        axum::http::Request::builder()
            .method("POST")
            .uri("/admin/aliases/fast/enabled")
            .header("cookie", "session=fake-test-token")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("hx-request", "true")
            .header("hx-current-url", url)
            .body(axum::body::Body::from("enabled=false"))
            .expect("request")
    };
    for (url, detail) in [
        ("https://console.example.com/admin/aliases/fast", true),
        ("http://localhost:3000/admin/aliases/fast?x=1#top", true),
        ("https://console.example.com/admin/aliases", false),
        ("https://console.example.com", false),
        (
            "https://console.example.com/?next=/admin/aliases/fast",
            false,
        ),
    ] {
        let response = router
            .clone()
            .oneshot(post_from(url))
            .await
            .expect("response");
        let body = body_string(response).await;
        assert_eq!(body.contains("Add target"), detail, "case={url}");
    }
}
