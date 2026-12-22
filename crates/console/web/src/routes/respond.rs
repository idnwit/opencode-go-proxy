//! Shared response shaping: htmx fragments, redirects, and error documents.

use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use ocp_console_usecases::ConsoleIdentity;
use ocp_kernel_accounts::Role;
use sycamore::prelude::*;

use crate::shell::{MainColumn, Nav};
use crate::{shell, ssr};

/// Requires the admin role; `/admin` routes return 403 for members.
pub(crate) fn require_admin(identity: &ConsoleIdentity) -> Result<(), Response> {
    if identity.role() == Role::Admin {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, Html(forbidden_page())).into_response())
    }
}

fn forbidden_page() -> String {
    ssr::render(|| {
        view! {
            MainColumn {
                header(class="fe-pagehead") { h1(class="fe-pagehead__title") { "Forbidden" } }
                div(class="fe-empty") {
                    p(class="fe-empty__body") { "This console area requires the admin role." }
                }
            }
        }
    })
}

/// Returns whether the request came from htmx.
pub(crate) fn is_htmx(headers: &HeaderMap) -> bool {
    headers.contains_key("hx-request")
}

/// Wraps one main fragment in the full shell for plain navigation, or returns
/// the bare fragment for htmx requests (`HX-Request` awareness).
///
/// Fragment responses carry `HX-Reswap: outerHTML`: every page renders one
/// `<main class="content">`, so swapping the fragment with the default
/// `innerHTML` strategy would nest a second `<main>` inside the existing one.
pub(crate) fn respond(
    headers: &HeaderMap,
    identity: &ConsoleIdentity,
    title: &str,
    nav: Nav,
    main: impl FnOnce() -> View,
) -> Response {
    if is_htmx(headers) {
        let mut response = Html(ssr::render(main)).into_response();
        response.headers_mut().insert(
            axum::http::header::HeaderName::from_static("hx-reswap"),
            axum::http::HeaderValue::from_static("outerHTML"),
        );
        return response;
    }
    // The sidebar shows the verified email claim when the token carries one,
    // falling back to the opaque user id — both derive only from the JWT.
    let display = identity
        .email()
        .unwrap_or_else(|| identity.user_id().as_str())
        .to_owned();
    let admin = identity.role() == Role::Admin;
    let title = title.to_owned();
    Html(ssr::render_document(move || {
        let main = main();
        shell::document_shell(&title, nav, &display, admin, main)
    }))
    .into_response()
}

/// Redirects a successful form mutation: htmx gets `HX-Redirect` so the
/// browser performs a full navigation instead of swapping a whole page into
/// a modal or detail target; plain form posts get a `303`.
pub(crate) fn redirect_or_hx(headers: &HeaderMap, location: &str) -> Response {
    if is_htmx(headers) {
        let mut response = StatusCode::OK.into_response();
        if let Ok(value) = axum::http::HeaderValue::from_str(location) {
            response.headers_mut().insert(
                axum::http::header::HeaderName::from_static("hx-redirect"),
                value,
            );
        }
        return response;
    }
    Redirect::to(location).into_response()
}

/// Returns a styled standalone error document for non-htmx form failures
/// while keeping a `200` fragment for htmx so htmx swaps the message visibly.
pub(crate) fn fragment_or_error(
    headers: &HeaderMap,
    status: StatusCode,
    fragment: String,
    title: &'static str,
    message: &'static str,
) -> Response {
    if is_htmx(headers) {
        return (StatusCode::OK, Html(fragment)).into_response();
    }
    error_document(status, title, message)
}

/// Standalone styled error page for direct form submissions and unknown
/// routes that do not render through the app shell.
pub(crate) fn error_document(
    status: StatusCode,
    title: &'static str,
    message: &'static str,
) -> Response {
    let body = ssr::render_document(move || {
        view! {
            html(lang="en") {
                head {
                    meta(charset="utf-8")
                    meta(name="viewport", content="width=device-width, initial-scale=1")
                    meta(name="color-scheme", content="dark")
                    title { (format!("{title} · opencode-go-proxy")) }
                    link(rel="stylesheet", href="/static/tokens.css")
                    link(rel="stylesheet", href="/static/components.css")
                }
                body(class="fe-root") {
                    div(class="fe-auth") {
                        div(class="fe-auth__card") {
                            div(class="fe-auth__brand") {
                                span(class="fe-mark") {}
                                "opencode-go-proxy"
                            }
                            h1(class="fe-auth__title") { (title) }
                            p(class="fe-muted") { (message) }
                            a(class="fe-btn fe-btn--primary", href="/") { "Back to console" }
                        }
                    }
                }
            }
        }
    });
    (status, Html(body)).into_response()
}

/// Marks a secret-bearing response uncacheable: token plaintext and captured
/// trace bodies must never reach a browser or proxy cache.
pub(crate) fn no_store(html: String) -> Response {
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Html(html),
    )
        .into_response()
}

pub(crate) fn internal_error() -> Response {
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}
