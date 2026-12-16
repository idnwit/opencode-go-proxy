#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod routes;
mod server;
mod types;

pub use routes::inference_router;
pub use server::HttpServer;
pub use types::{ErasedExchange, HttpConfig, HttpError, InferenceOpen, OpenFuture};

/// Builds the type-erased inference open closure from a concrete forwarding
/// service in composition code.
///
/// The macro expands at the call site so the handler and exchange types are
/// concrete there: their `async fn` trait futures are then provably `Send`,
/// which generic library code cannot prove for `async fn` in trait contracts.
/// The exchange lives inside the response stream state: dropping the stream —
/// downstream disconnect — drops the exchange and cancels upstream. Exchange
/// errors surface as one terminal `Err` stream item, so the transport aborts
/// the response body instead of presenting silent truncation as a clean EOF.
///
/// ```ignore
/// let forwarder = std::sync::Arc::new(forwarder);
/// let open = ocp_edge_http::erase_inference!(forwarder);
/// ```
#[macro_export]
macro_rules! erase_inference {
    ($forwarder:expr) => {{
        let forwarder = $forwarder;
        ::std::sync::Arc::new(move |request: ::ocp_edge_api::InferenceRequest| {
            let forwarder = ::std::sync::Arc::clone(&forwarder);
            let future = async move {
                let exchange = ::ocp_edge_api::InferenceHandler::open(&*forwarder, request).await?;
                let head = ::ocp_edge_api::InferenceResponseHead::new(
                    ::ocp_edge_api::InferenceExchange::head(&exchange).status(),
                    ::ocp_edge_api::InferenceExchange::head(&exchange)
                        .headers()
                        .iter()
                        .map(|h| {
                            ::ocp_edge_api::DownstreamHeader::new(
                                h.name().to_owned(),
                                h.value().to_owned(),
                            )
                        })
                        .collect(),
                );
                // Exchange errors surface as one terminal `Err` item rather
                // than silent EOF: the transport then aborts the body
                // mid-stream, the only honest failure signal once the status
                // line is committed. Erasure boundary constraint: the item
                // type is `Result<Vec<u8>, ProxyError>` because axum body
                // streams require a typed error per frame.
                let stream = ::futures_util::stream::unfold(
                    ::std::option::Option::Some(exchange),
                    |state| async move {
                        let mut exchange = state?;
                        match ::ocp_edge_api::InferenceExchange::next_chunk(&mut exchange).await {
                            ::std::result::Result::Ok(::std::option::Option::Some(chunk)) => {
                                ::std::option::Option::Some((
                                    ::std::result::Result::Ok(chunk),
                                    ::std::option::Option::Some(exchange),
                                ))
                            }
                            ::std::result::Result::Ok(::std::option::Option::None) => {
                                ::std::option::Option::None
                            }
                            ::std::result::Result::Err(error) => ::std::option::Option::Some((
                                ::std::result::Result::Err(error),
                                ::std::option::Option::None,
                            )),
                        }
                    },
                );
                ::std::result::Result::Ok($crate::ErasedExchange::new(
                    head,
                    ::std::boxed::Box::pin(stream),
                ))
            };
            ::std::boxed::Box::pin(future) as $crate::OpenFuture
        }) as $crate::InferenceOpen
    }};
}
