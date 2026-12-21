//! Pool page structure and mutation-flow tests over the in-process harness.

use axum::http::StatusCode;
use tower::ServiceExt;

use ocp_kernel_keypool::{DisableReason, KeyId, KeyLifecycle, KeyStatus, UpstreamMeters};

use crate::testsupport::{VerdictKind, authed, authed_post, body_string, harness, harness_pool};

const KEY_A: &str = "oc_sk_9f2abcdef1x7yzaa";
const KEY_B: &str = "oc_sk_44bdcdef12m2n3bb";

fn status(id: &str, lifecycle: KeyLifecycle, sticky: usize) -> KeyStatus {
    KeyStatus::new(
        KeyId::new(id),
        lifecycle,
        sticky,
        UpstreamMeters::new(None, None, None),
    )
}

async fn pool_router() -> axum::Router {
    let statuses = vec![
        status("k1", KeyLifecycle::Active, 41),
        status("k2", KeyLifecycle::Cooldown, 8)
            .with_cooldown_until(Some(crate::testsupport::NOW + 192)),
        status("k3", KeyLifecycle::Disabled, 0)
            .with_disabled_reason(Some(DisableReason::InvalidCredential)),
    ];
    let (router, _, _) = harness_pool(
        &[
            ("k1", KEY_A),
            ("k2", KEY_B),
            ("k3", "oc_sk_82c4cdef13h0h0cc"),
        ],
        statuses,
    )
    .await;
    router
}

#[tokio::test]
async fn pool_page_renders_design_structure() {
    let router = pool_router().await;
    let response = router
        .oneshot(authed("/admin/pool"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    let cases = [
        ("<h1 class=\"fe-pagehead__title\">Key pool</h1>", "title"),
        (
            "class=\"fe-nav__item\" href=\"/admin/pool\" aria-current=\"page\"",
            "pool nav active",
        ),
        ("Active keys", "kpi active"),
        ("Cooldown", "kpi cooldown"),
        ("Sessions sticky", "kpi sticky"),
        ("<th>Key</th>", "key column"),
        ("<th>State</th>", "state column"),
        ("<th class=\"num\">Sticky</th>", "sticky column"),
        ("<th>Rolling 5h</th>", "rolling column"),
        ("<th>Weekly</th>", "weekly column"),
        ("<th>Monthly</th>", "monthly column"),
        ("<th>Free models</th>", "free models column"),
        (
            "hx-post=\"/admin/pool/keys/k1/free-models/disable\"",
            "free models toggle",
        ),
        ("<th>Trace</th>", "trace column"),
        (
            "hx-post=\"/admin/pool/keys/k1/trace/enable\"",
            "trace toggle",
        ),
        ("oc_sk_9f2a…yzaa", "masked key form"),
        ("added", "added date line"),
        ("fe-badge fe-badge--ok", "active pill"),
        ("cooldown 3m12s", "cooldown countdown pill"),
        ("invalid credential", "disabled reason"),
        ("fe-meter", "meter gauges"),
        ("32%", "rolling percent"),
        ("resets in 3d", "weekly reset hint"),
        ("rate-limited", "monthly meter limited"),
        ("hx-get=\"/admin/pool/keys/new\"", "add key modal action"),
        ("hx-trigger=\"every 30s", "htmx poll refresh"),
        ("Selection is sticky-session first", "table note"),
        ("class=\"fe-muted\"", "disabled row dimmed"),
        ("hx-confirm=\"Disable this key?", "disable confirmation"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
    // Key material never renders beyond the masked fragments.
    assert!(!body.contains(KEY_A), "case=full key never rendered");
    assert!(!body.contains(KEY_B), "case=second key never rendered");
}

#[tokio::test]
async fn pool_live_fragment_is_bare_live_region() {
    let router = pool_router().await;
    let response = router
        .oneshot(authed("/admin/pool/live"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    assert!(body.contains("id=\"pool-live\""), "case=self-perpetuating");
    assert!(!body.contains("<!doctype"), "case=fragment not document");
    assert!(body.contains("fe-stats"), "case=kpis inside");
    assert!(body.contains("fe-table"), "case=table inside");
}

#[tokio::test]
async fn add_key_flow_validates_and_propagates() {
    let statuses = vec![status("k1", KeyLifecycle::Active, 1)];
    let (router, added, _) = harness_pool(&[("k1", KEY_A)], statuses).await;

    // Shape validation fails closed with the dialog error fragment.
    let invalid = router
        .clone()
        .oneshot(authed_post("/admin/pool/keys", "key=oc_sk_short"))
        .await
        .expect("response");
    assert_eq!(
        invalid.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "case=422"
    );
    let body = body_string(invalid).await;
    assert!(body.contains("alphanumeric body"), "case=shape error shown");
    assert_no_hydration_artifacts(&body, "add-key error dialog");

    // Duplicate material conflicts.
    let duplicate = router
        .clone()
        .oneshot(authed_post("/admin/pool/keys", &format!("key={KEY_A}")))
        .await
        .expect("response");
    assert_eq!(
        duplicate.status(),
        StatusCode::CONFLICT,
        "case=409 duplicate"
    );
    assert_no_hydration_artifacts(&body_string(duplicate).await, "add-key conflict dialog");

    // A valid key is accepted, enters the runtime pool, and the response
    // raises the client event the live region listens for.
    let created = router
        .clone()
        .oneshot(authed_post(
            "/admin/pool/keys",
            "key=oc_sk_newkey0000000001",
        ))
        .await
        .expect("response");
    assert_eq!(created.status(), StatusCode::OK, "case=created");
    let trigger = created
        .headers()
        .get("hx-trigger")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert_eq!(trigger, "poolkeyschanged", "case=client refresh event");
    assert_eq!(added.lock().expect("spy").len(), 1, "case=runtime addition");

    // Server-side truth refresh (M4): the response IS the re-rendered live
    // fragment retargeted onto `#pool-live`, plus the out-of-band swap that
    // closes the modal — no dependence on the event reaching a listener.
    let retarget = created
        .headers()
        .get("hx-retarget")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert_eq!(retarget, "#pool-live", "case=retarget header");
    let reswap = created
        .headers()
        .get("hx-reswap")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert_eq!(reswap, "outerHTML", "case=reswap header");
    let body = body_string(created).await;
    assert_no_hydration_artifacts(&body, "add-key response");
    assert!(
        body.contains(r#"id="pool-live""#),
        "case=refreshed live fragment in response"
    );
    assert!(
        body.contains(r#"id="key-dialog" hx-swap-oob="true""#),
        "case=out-of-band dialog close"
    );
    assert!(
        body.contains("oc_sk_new"),
        "case=new key row present in refreshed fragment"
    );
}

#[tokio::test]
async fn disable_enable_posts_return_live_fragments() {
    let statuses = vec![status("k1", KeyLifecycle::Active, 1)];
    let (router, _, enabled) = harness_pool(&[("k1", KEY_A)], statuses).await;

    let disabled = router
        .clone()
        .oneshot(authed_post("/admin/pool/keys/k1/disable", ""))
        .await
        .expect("response");
    assert_eq!(disabled.status(), StatusCode::OK, "case=disable ok");
    assert_eq!(
        disabled
            .headers()
            .get("hx-retarget")
            .and_then(|value| value.to_str().ok()),
        Some("#pool-live"),
        "case=disable retargets live region"
    );
    assert_eq!(
        disabled
            .headers()
            .get("hx-reswap")
            .and_then(|value| value.to_str().ok()),
        Some("outerHTML"),
        "case=disable swaps outerHTML"
    );
    let body = body_string(disabled).await;
    assert_no_hydration_artifacts(&body, "disable response");
    assert!(
        body.contains("id=\"pool-live\""),
        "case=disable returns live fragment"
    );
    assert!(
        body.contains(r#"id="key-dialog" hx-swap-oob="true""#),
        "case=disable closes modal out-of-band"
    );
    assert!(body.contains("oc_sk_9f2a…yzaa"), "case=masked in fragment");
    assert!(
        body.contains("class=\"fe-muted\""),
        "case=disabled row rendered in live fragment"
    );
    assert_eq!(
        enabled.lock().expect("spy").as_slice(),
        &[(KeyId::new("k1"), false)],
        "case=runtime propagation"
    );

    let enabled_response = router
        .clone()
        .oneshot(authed_post("/admin/pool/keys/k1/enable", ""))
        .await
        .expect("response");
    assert_eq!(enabled_response.status(), StatusCode::OK, "case=enable ok");
    assert_eq!(
        enabled_response
            .headers()
            .get("hx-retarget")
            .and_then(|value| value.to_str().ok()),
        Some("#pool-live"),
        "case=enable retargets live region"
    );
    let enabled_body = body_string(enabled_response).await;
    assert_no_hydration_artifacts(&enabled_body, "enable response");
    assert!(
        enabled_body.contains("id=\"pool-live\""),
        "case=enable returns live fragment: {enabled_body}"
    );
    assert!(
        !enabled_body.contains("class=\"fe-muted\""),
        "case=enabled row no longer dimmed"
    );
    assert_eq!(
        enabled.lock().expect("spy").as_slice(),
        &[(KeyId::new("k1"), false), (KeyId::new("k1"), true)],
        "case=enable propagation"
    );

    let missing = router
        .oneshot(authed_post("/admin/pool/keys/unknown/disable", ""))
        .await
        .expect("response");
    assert_eq!(missing.status(), StatusCode::NOT_FOUND, "case=unknown key");
}

#[tokio::test]
async fn free_models_toggle_posts_flip_state_and_persist() {
    let statuses = vec![status("k1", KeyLifecycle::Active, 2)];
    let (router, _, _) = harness_pool(&[("k1", KEY_A)], statuses).await;

    let disabled = router
        .clone()
        .oneshot(authed_post("/admin/pool/keys/k1/free-models/disable", ""))
        .await
        .expect("response");
    assert_eq!(
        disabled.status(),
        StatusCode::OK,
        "case=disable free models"
    );
    assert_eq!(
        disabled
            .headers()
            .get("hx-retarget")
            .and_then(|v| v.to_str().ok()),
        Some("#pool-live"),
        "case=disable retargets live region"
    );
    let disabled_body = body_string(disabled).await;
    assert_no_hydration_artifacts(&disabled_body, "free-models disable response");
    assert!(
        disabled_body.contains("hx-post=\"/admin/pool/keys/k1/free-models/enable\""),
        "case=flipped to enable url: {disabled_body}"
    );
    assert!(
        disabled_body.contains("aria-pressed=\"false\""),
        "case=aria-pressed false: {disabled_body}"
    );
    assert!(
        disabled_body.contains(">off</button>"),
        "case=off label: {disabled_body}"
    );

    // Persists across subsequent live-fragment loads.
    let live = router
        .clone()
        .oneshot(authed("/admin/pool/live"))
        .await
        .expect("response");
    assert_eq!(live.status(), StatusCode::OK);
    let live_body = body_string(live).await;
    assert!(
        live_body.contains("hx-post=\"/admin/pool/keys/k1/free-models/enable\"")
            && live_body.contains("aria-pressed=\"false\""),
        "case=persisted across reload: {live_body}"
    );

    // Re-enabling flips back to on.
    let enabled = router
        .clone()
        .oneshot(authed_post("/admin/pool/keys/k1/free-models/enable", ""))
        .await
        .expect("response");
    assert_eq!(enabled.status(), StatusCode::OK, "case=enable free models");
    let enabled_body = body_string(enabled).await;
    assert_no_hydration_artifacts(&enabled_body, "free-models enable response");
    assert!(
        enabled_body.contains("hx-post=\"/admin/pool/keys/k1/free-models/disable\""),
        "case=flipped back to disable url: {enabled_body}"
    );
    assert!(
        enabled_body.contains("aria-pressed=\"true\"") && enabled_body.contains(">on</button>"),
        "case=on label and aria-pressed true: {enabled_body}"
    );

    let missing = router
        .oneshot(authed_post(
            "/admin/pool/keys/unknown/free-models/disable",
            "",
        ))
        .await
        .expect("response");
    assert_eq!(missing.status(), StatusCode::NOT_FOUND, "case=unknown key");
}

#[tokio::test]
async fn pool_routes_require_admin() {
    let router = harness(VerdictKind::Member).await;
    let cases = ["/admin/pool", "/admin/pool/live", "/admin/pool/keys/new"];
    for path in cases {
        let response = router
            .clone()
            .oneshot(authed(path))
            .await
            .expect("response");
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "case={path} forbidden for member"
        );
    }
    let posted = router
        .clone()
        .oneshot(authed_post(
            "/admin/pool/keys",
            "key=oc_sk_newkey0000000001",
        ))
        .await
        .expect("response");
    assert_eq!(
        posted.status(),
        StatusCode::FORBIDDEN,
        "case=mutation forbidden for member"
    );

    // Members never toggle keys either: enable/disable posts are guarded
    // like every `/admin` mutation (`docs/specs/console/06-key-pool.md`
    // actions rule 3).
    for path in [
        "/admin/pool/keys/k1/disable",
        "/admin/pool/keys/k1/enable",
        "/admin/pool/keys/k1/free-models/disable",
        "/admin/pool/keys/k1/free-models/enable",
    ] {
        let response = router
            .clone()
            .oneshot(authed_post(path, ""))
            .await
            .expect("response");
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "case={path} forbidden for member"
        );
    }

    let delete_req = axum::http::Request::builder()
        .method("DELETE")
        .uri("/admin/pool/keys/k1")
        .header("cookie", "__session=fake-test-token")
        .body(axum::body::Body::empty())
        .expect("request");
    let deleted = router.oneshot(delete_req).await.expect("response");
    assert_eq!(
        deleted.status(),
        StatusCode::FORBIDDEN,
        "case=delete forbidden for member"
    );
}

#[tokio::test]
async fn delete_key_removes_row_and_returns_refreshed_live_fragment() {
    let router = pool_router().await;
    let delete_req = axum::http::Request::builder()
        .method("DELETE")
        .uri("/admin/pool/keys/k1")
        .header("cookie", "__session=fake-test-token")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.clone().oneshot(delete_req).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=delete succeeds");
    assert_eq!(
        response
            .headers()
            .get("hx-retarget")
            .and_then(|v| v.to_str().ok()),
        Some("#pool-live"),
        "case=retargets live region"
    );
    let body = body_string(response).await;
    assert_no_hydration_artifacts(&body, "delete key response");
    assert!(
        !body.contains("/admin/pool/keys/k1/disable"),
        "case=deleted key absent from refreshed table: {body}"
    );
    assert!(
        body.contains("/admin/pool/keys/k2/disable"),
        "case=remaining keys preserved"
    );

    let missing_req = axum::http::Request::builder()
        .method("DELETE")
        .uri("/admin/pool/keys/unknown")
        .header("cookie", "__session=fake-test-token")
        .body(axum::body::Body::empty())
        .expect("request");
    let missing = router.oneshot(missing_req).await.expect("response");
    assert_eq!(missing.status(), StatusCode::NOT_FOUND, "case=unknown key");
}

/// Absent meters render as `—`, never as a fabricated zero percent — a key
/// whose upstream poll failed or never ran must look unknown, not empty
/// (`docs/specs/console/06-key-pool.md` rule 4).
#[test]
fn absent_meter_renders_dash_never_zero_percent() {
    let row = ocp_console_usecases::PoolKeyRow {
        provider: "opencode-go".to_owned(),
        availability: None,
        supports_balance: false,
        key_id: KeyId::new("k1"),
        masked: "oc_sk_abcd…wxyz".to_owned(),
        added_at_unix: crate::testsupport::NOW - 86_400,
        lifecycle: KeyLifecycle::Active,
        cooldown_remaining_secs: None,
        disabled_reason: None,
        sticky_sessions: 0,
        rolling: None,
        weekly: None,
        monthly: None,
        rate_limited_skip: false,
        free_models_enabled: true,
        trace_enabled: false,
    };
    let html = crate::pages::admin_pool::row_html(&row, crate::testsupport::NOW);
    let dash_count = html.matches("<span>—</span>").count();
    assert_eq!(dash_count, 3, "case=three tier dashes: {html}");
    assert!(
        !html.contains("<span>0%</span>"),
        "case=never a fabricated zero percent: {html}"
    );
}

fn assert_no_hydration_artifacts(body: &str, case: &str) {
    for marker in ["data-hk", "<!--t-->", "<!--/-->", "<!-->"] {
        assert!(
            !body.contains(marker),
            "case={case} marker={marker}: {body}"
        );
    }
}

#[test]
fn pool_fragments_escape_hostile_text_and_strip_hydration_markers() {
    let row = ocp_console_usecases::PoolKeyRow {
        provider: "opencode-go".to_owned(),
        availability: None,
        supports_balance: false,
        key_id: KeyId::new("k1"),
        masked: "</div><script>alert(1)</script>".to_owned(),
        added_at_unix: crate::testsupport::NOW - 86_400,
        lifecycle: KeyLifecycle::Active,
        cooldown_remaining_secs: None,
        disabled_reason: None,
        sticky_sessions: 0,
        rolling: None,
        weekly: None,
        monthly: None,
        rate_limited_skip: false,
        free_models_enabled: true,
        trace_enabled: false,
    };
    let html = crate::pages::admin_pool::row_html(&row, crate::testsupport::NOW);
    assert_no_hydration_artifacts(&html, "row html");
    assert!(
        !html.contains("<script>alert(1)</script>"),
        "case=no raw script in row: {html}"
    );
    assert!(
        html.contains("&lt;/div&gt;&lt;script&gt;alert(1)&lt;/script&gt;"),
        "case=masked escaped: {html}"
    );
    let dialog = crate::pages::admin_pool::add_key_dialog(Some("</p><script>alert(2)</script>"));
    assert_no_hydration_artifacts(&dialog, "add-key dialog");
    assert!(
        !dialog.contains("<script>alert(2)</script>"),
        "case=no raw script in dialog: {dialog}"
    );
    assert!(
        dialog.contains("&lt;/p&gt;&lt;script&gt;alert(2)&lt;/script&gt;"),
        "case=dialog error escaped: {dialog}"
    );
}

#[tokio::test]
async fn pool_responses_carry_no_hydration_markers() {
    let router = pool_router().await;
    for path in ["/admin/pool", "/admin/pool/live", "/admin/pool/keys/new"] {
        let response = router
            .clone()
            .oneshot(authed(path))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK, "case={path}");
        let body = body_string(response).await;
        assert_no_hydration_artifacts(&body, path);
    }
}

#[tokio::test]
async fn trace_toggle_posts_flip_state_and_persist() {
    let router = pool_router().await;
    let enabled = router
        .clone()
        .oneshot(authed_post("/admin/pool/keys/k1/trace/enable", ""))
        .await
        .expect("enable trace");
    assert_eq!(enabled.status(), StatusCode::OK, "case=enable trace ok");
    assert_eq!(
        enabled
            .headers()
            .get("hx-retarget")
            .and_then(|v| v.to_str().ok()),
        Some("#pool-live"),
        "case=retargets live region"
    );
    let body = body_string(enabled).await;
    assert!(
        body.contains("hx-post=\"/admin/pool/keys/k1/trace/disable\""),
        "case=flips to disable action: {body}"
    );
    assert!(
        body.contains("aria-pressed=\"true\""),
        "case=aria pressed true: {body}"
    );

    let disabled = router
        .oneshot(authed_post("/admin/pool/keys/k1/trace/disable", ""))
        .await
        .expect("disable trace");
    assert_eq!(disabled.status(), StatusCode::OK, "case=disable trace ok");
    let body = body_string(disabled).await;
    assert!(
        body.contains("hx-post=\"/admin/pool/keys/k1/trace/enable\""),
        "case=flips back to enable action: {body}"
    );
}
