//! Static asset routes for the server-rendered console.
//!
//! Split from `routes.rs` as part of reducing that legacy over-budget module;
//! the served bytes and paths are unchanged.

use axum::http::header::CONTENT_TYPE;
use axum::response::IntoResponse;
use axum::routing::get;

use crate::ops::ConsoleOperations;
use crate::routes::Shared;

/// Routes immutable console assets served from embedded bytes.
pub(crate) fn static_routes<B: ConsoleOperations>() -> axum::Router<Shared<B>> {
    axum::Router::new()
        .route("/static/tokens.css", get(static_tokens_css))
        .route("/static/components.css", get(static_components_css))
        .route("/static/uplot.min.css", get(static_uplot_css))
        .route("/static/htmx.min.js", get(static_htmx_js))
        .route("/static/uplot.min.js", get(static_uplot_js))
}

async fn static_tokens_css() -> impl IntoResponse {
    (
        [(CONTENT_TYPE, "text/css")],
        include_str!("../static/tokens.css"),
    )
}

async fn static_components_css() -> impl IntoResponse {
    (
        [(CONTENT_TYPE, "text/css")],
        include_str!("../static/components.css"),
    )
}

async fn static_uplot_css() -> impl IntoResponse {
    (
        [(CONTENT_TYPE, "text/css")],
        include_str!("../static/uplot.min.css"),
    )
}

async fn static_htmx_js() -> impl IntoResponse {
    (
        [(CONTENT_TYPE, "application/javascript")],
        include_str!("../static/htmx.min.js"),
    )
}

async fn static_uplot_js() -> impl IntoResponse {
    (
        [(CONTENT_TYPE, "application/javascript")],
        include_str!("../static/uplot.min.js"),
    )
}
