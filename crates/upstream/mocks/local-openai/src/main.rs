//! Standalone mock local-openai server for containerized dev deployments.
//! Binds `MOCK_BIND` (default `0.0.0.0:9292`); behavior flips through
//! `POST /mock-control/behavior?value=429` or `500`.

use ocp_mock_local_openai::MockLocalOpenAi;

#[tokio::main]
async fn main() {
    let bind = std::env::var("MOCK_BIND").unwrap_or_else(|_| "0.0.0.0:9292".to_owned());
    let mock = MockLocalOpenAi::spawn_on(&bind).await;
    eprintln!("mock local-openai listening on {}", mock.url());
    std::future::pending::<()>().await;
}
