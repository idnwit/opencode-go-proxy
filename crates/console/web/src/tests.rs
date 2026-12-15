//! Auth middleware tests: missing, expired, invalid, and valid sessions, the
//! handshake redirect condition, and the admin guard.

use axum::http::{Request, StatusCode};
use tower::ServiceExt;

use crate::testsupport::{VerdictKind, authed, body_string, get, harness};

#[tokio::test]
async fn missing_session_redirects_to_sign_in() {
    let router = harness(VerdictKind::Member);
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
async fn absent_session_with_clerk_cookies_handshakes_307() {
    let router = harness(VerdictKind::Member);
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
    let router = harness(VerdictKind::Expired);
    let response = router.oneshot(authed("/")).await.expect("response");
    assert_eq!(
        response.status(),
        StatusCode::TEMPORARY_REDIRECT,
        "case=expired handshake"
    );
}

#[tokio::test]
async fn invalid_session_goes_to_sign_in() {
    let router = harness(VerdictKind::Invalid);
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
    let router = harness(VerdictKind::Member);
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
    let router = harness(VerdictKind::Member);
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
    let router = harness(VerdictKind::Admin);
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
async fn hx_request_returns_fragment_without_shell() {
    let router = harness(VerdictKind::Member);
    let request = Request::builder()
        .uri("/")
        .header("cookie", "__session=fake-test-token")
        .header("hx-request", "true")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    let body = body_string(response).await;
    assert!(
        body.contains("<main class=\"content\">"),
        "case=main fragment"
    );
    assert!(
        !body.contains("<!doctype html>"),
        "case=no shell in fragment"
    );
    assert!(
        !body.contains("class=\"sidebar\""),
        "case=no sidebar in fragment"
    );
}
