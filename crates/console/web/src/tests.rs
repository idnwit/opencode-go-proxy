//! Auth middleware tests: missing, expired, invalid, and valid sessions, the
//! handshake redirect condition, and the admin guard.

use axum::http::{Request, StatusCode};
use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_storage_contract::AccountStore;
use tower::ServiceExt;

use crate::testsupport::{
    VerdictKind, authed, authed_post, body_string, get, harness, harness_dev, harness_with_storage,
};

#[tokio::test]
async fn missing_session_redirects_to_sign_in() {
    let router = harness(VerdictKind::Member).await;
    let response = router.oneshot(get("/")).await.expect("response");
    assert_eq!(response.status(), StatusCode::SEE_OTHER, "case=redirect");
    let location = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert_eq!(location, "/sign-in", "case=sign-in target");
}

#[tokio::test]
async fn dev_auth_mode_verifies_requests_without_cookie() {
    // `docs/specs/console/01-identity.md` dev-mode rule 1: with dev auth the
    // console treats every request as verified even when no `__session`
    // cookie exists at all.
    let router = harness_dev(VerdictKind::Member).await;
    let response = router.oneshot(get("/")).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=dev dashboard");
    let body = body_string(response).await;
    assert!(
        body.contains("an@example.com"),
        "case=verified identity renders"
    );
}

#[tokio::test]
async fn non_dev_mode_still_redirects_without_cookie() {
    let router = harness(VerdictKind::Member).await;
    let response = router.oneshot(get("/")).await.expect("response");
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "case=clerk mode unchanged"
    );
}

#[tokio::test]
async fn absent_session_with_clerk_cookies_handshakes_307() {
    let router = harness(VerdictKind::Member).await;
    let request = Request::builder()
        .uri("/")
        .header("cookie", "__client_uat=12345")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(
        response.status(),
        StatusCode::TEMPORARY_REDIRECT,
        "case=307 handshake"
    );
    let location = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        location.starts_with("https://clerk.example.com/v1/client/handshake?redirect_url="),
        "case=handshake url"
    );
    assert!(
        location.contains("http%3A%2F%2Flocalhost%3A3000%2F"),
        "case=redirect_url encoded"
    );
}

#[tokio::test]
async fn expired_session_handshakes_307() {
    let router = harness(VerdictKind::Expired).await;
    let response = router.oneshot(authed("/")).await.expect("response");
    assert_eq!(
        response.status(),
        StatusCode::TEMPORARY_REDIRECT,
        "case=expired handshake"
    );
}

#[tokio::test]
async fn invalid_session_goes_to_sign_in() {
    let router = harness(VerdictKind::Invalid).await;
    let response = router.oneshot(authed("/")).await.expect("response");
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "case=invalid sign-in redirect"
    );
}

#[tokio::test]
async fn no_console_page_renders_for_unverified_session() {
    // Spec invariant: every authenticated area redirects when unverified.
    let router = harness(VerdictKind::Member).await;
    let cases = [
        "/",
        "/tokens",
        "/requests",
        "/admin/usage",
        "/admin/members",
        "/admin/teams",
    ];
    for path in cases {
        let response = router.clone().oneshot(get(path)).await.expect("response");
        assert!(
            response.status().is_redirection(),
            "case={path} redirects unverified"
        );
    }
}

#[tokio::test]
async fn admin_pages_forbidden_for_members() {
    let router = harness(VerdictKind::Member).await;
    let cases = ["/admin/usage", "/admin/members", "/admin/teams"];
    for path in cases {
        let response = router
            .clone()
            .oneshot(authed(path))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "case={path} 403");
    }
}

#[tokio::test]
async fn admin_pages_render_for_admins() {
    let router = harness(VerdictKind::Admin).await;
    let cases = [
        "/admin/usage",
        "/admin/members",
        "/admin/teams",
        "/admin/members/user-1",
    ];
    for path in cases {
        let response = router
            .clone()
            .oneshot(authed(path))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK, "case={path} renders");
    }
}

#[tokio::test]
async fn disabled_member_is_rejected_before_page_or_action() {
    let (router, storage) = harness_with_storage(VerdictKind::Member).await;
    let disabled = Member::new(
        UserId::new("user-1"),
        "clerk-user-1".to_owned(),
        "an@example.com".to_owned(),
        "An Nguyen".to_owned(),
        Role::Member,
        false,
        None,
    )
    .expect("valid disabled member");
    storage
        .upsert_member(&disabled)
        .await
        .expect("seed disabled member");

    for path in ["/", "/tokens", "/requests", "/admin/pool"] {
        let response = router
            .clone()
            .oneshot(authed(path))
            .await
            .expect("response");
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "case=disabled member rejected on {path}"
        );
    }
    let action = router
        .oneshot(authed_post("/tokens", "name=blocked"))
        .await
        .expect("response");
    assert_eq!(
        action.status(),
        StatusCode::UNAUTHORIZED,
        "case=disabled member rejected on mutation"
    );
}

#[tokio::test]
async fn route_authorization_uses_refreshed_stored_role() {
    // A verified admin claim refreshes a stale stored member role before the
    // admin guard runs.
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    let stale_member = Member::new(
        UserId::new("admin-1"),
        "clerk-admin-1".to_owned(),
        "admin@example.com".to_owned(),
        "Admin".to_owned(),
        Role::Member,
        true,
        None,
    )
    .expect("valid member");
    storage
        .upsert_member(&stale_member)
        .await
        .expect("seed stale role");
    let response = router
        .oneshot(authed("/admin/pool"))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "case=promoted stored admin renders admin page"
    );
    let promoted = storage
        .find_member(&UserId::new("admin-1"))
        .await
        .expect("member lookup")
        .expect("member");
    assert_eq!(promoted.role(), Role::Admin, "case=stored role refreshed");

    // A member claim never demotes a stored admin: admin-set and
    // bootstrap-granted roles persist until an admin revokes them, so the
    // stored admin still renders the admin page.
    let (router, storage) = harness_with_storage(VerdictKind::Member).await;
    let stored_admin = Member::new(
        UserId::new("user-1"),
        "clerk-user-1".to_owned(),
        "an@example.com".to_owned(),
        "An Nguyen".to_owned(),
        Role::Admin,
        true,
        None,
    )
    .expect("valid admin");
    storage
        .upsert_member(&stored_admin)
        .await
        .expect("seed stored admin");
    let response = router
        .oneshot(authed("/admin/pool"))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "case=stored admin kept under member claim"
    );
    let kept = storage
        .find_member(&UserId::new("user-1"))
        .await
        .expect("member lookup")
        .expect("member");
    assert_eq!(kept.role(), Role::Admin, "case=stored role never demoted");
}

#[tokio::test]
async fn hx_request_returns_fragment_without_shell() {
    let router = harness(VerdictKind::Member).await;
    let request = Request::builder()
        .uri("/")
        .header("cookie", "__session=fake-test-token")
        .header("hx-request", "true")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    let body = body_string(response).await;
    assert!(
        body.contains("<main class=\"fe-main\">"),
        "case=main fragment"
    );
    assert!(
        !body.contains("<!doctype html>"),
        "case=no shell in fragment"
    );
    assert!(
        !body.contains("class=\"fe-nav\""),
        "case=no sidebar in fragment"
    );
}

#[tokio::test]
async fn handshake_redirect_preserves_query_string() {
    let router = harness(VerdictKind::Member).await;
    let request = Request::builder()
        .uri("/?period=7d")
        .header("cookie", "__client_uat=12345")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(
        response.status(),
        StatusCode::TEMPORARY_REDIRECT,
        "case=307 handshake"
    );
    let location = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        location.contains("%3Fperiod%3D7d"),
        "case=query string survives in redirect_url, got {location}"
    );
}

#[tokio::test]
async fn sidebar_shows_verified_email_not_user_id() {
    let router = harness(VerdictKind::Member).await;
    let response = router.oneshot(authed("/")).await.expect("response");
    let body = body_string(response).await;
    assert!(
        body.contains(r#"<div class="fe-muted fe-mono">an@example.com</div>"#),
        "case=email in sidebar"
    );
    assert!(
        !body.contains(r#"<div class="fe-muted fe-mono">user-1</div>"#),
        "case=no raw user id in sidebar"
    );
}

#[tokio::test]
async fn logout_clears_all_clerk_cookies_with_attributes() {
    let router = harness(VerdictKind::Member).await;
    let request = Request::builder()
        .method("POST")
        .uri("/logout")
        .header("cookie", "__session=fake-test-token")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::SEE_OTHER, "case=redirect");
    let cookies: Vec<&str> = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    for name in ["__session", "__client_uat", "__clerk_db_jwt"] {
        assert!(
            cookies.iter().any(|c| c.starts_with(&format!("{name}="))),
            "case={name} cleared"
        );
    }
    for cookie in &cookies {
        assert!(cookie.contains("Max-Age=0"), "case=expiry zeroed");
        assert!(cookie.contains("HttpOnly"), "case=httponly");
        assert!(cookie.contains("Secure"), "case=secure");
        assert!(cookie.contains("SameSite=Lax"), "case=samesite");
    }
}

#[tokio::test]
async fn admin_trace_routes_require_admin() {
    let router = harness(VerdictKind::Member).await;
    for path in [
        "/admin/members/user-1/trace/enable",
        "/admin/members/user-1/trace/disable",
        "/admin/members/user-1/tokens/k-1/trace/enable",
        "/admin/members/user-1/tokens/k-1/trace/disable",
        "/admin/pool/keys/k1/trace/enable",
        "/admin/pool/keys/k1/trace/disable",
    ] {
        let response = router
            .clone()
            .oneshot(authed_post(path, ""))
            .await
            .expect("response");
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "case={path} requires admin"
        );
    }
}

#[tokio::test]
async fn dev_browser_query_triggers_handshake_redirect() {
    let router = harness(VerdictKind::Member).await;
    let response = router
        .oneshot(get("/?__clerk_db_jwt=tok"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        response
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let location = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    assert!(location.contains("__clerk_db_jwt=tok"));
    assert!(location.contains("suffixed_cookies=false"));
    assert!(
        location.contains("redirect_url=http%3A%2F%2Flocalhost%3A3000%2F&"),
        "case=dev browser stripped from redirect_url"
    );
}

#[tokio::test]
async fn signed_out_client_uat_zero_does_not_handshake_loop() {
    let router = harness(VerdictKind::Member).await;
    let request = Request::builder()
        .uri("/")
        .header("cookie", "__client_uat=0; __clerk_db_jwt=tok")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok()),
        Some("/sign-in")
    );
}

#[tokio::test]
async fn handshake_callback_sets_session_cookie_and_cleans_url() {
    let router = harness(VerdictKind::Member).await;
    let response = router
        .oneshot(get("/?__clerk_handshake=valid"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok()),
        Some("http://localhost:3000/")
    );
    assert_eq!(
        response
            .headers()
            .get("set-cookie")
            .and_then(|v| v.to_str().ok()),
        Some("__session=abc; Path=/")
    );
}
