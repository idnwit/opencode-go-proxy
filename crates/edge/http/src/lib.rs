#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod routes;
mod server;
mod types;

pub use routes::inference_router;
pub use server::HttpServer;
pub use types::{HttpConfig, HttpError};
