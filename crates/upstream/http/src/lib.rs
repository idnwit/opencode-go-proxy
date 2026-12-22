#![doc = include_str!("../README.md")]

mod body;
mod config;
mod error;
mod exchange;
mod head;
mod request;

pub use body::{catalog_from_json, read_bounded_body, read_bounded_meter_body};
pub use config::{is_valid_user_agent, normalize_base_url};
pub use exchange::RawExchange;
pub use head::response_head;
pub use request::{
    bearer_value, build_client, chained_user_agent, endpoint_url, finish_headers,
    pass_through_headers, send,
};
