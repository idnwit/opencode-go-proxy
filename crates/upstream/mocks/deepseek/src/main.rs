//! Standalone mock DeepSeek server for containerized dev deployments.
//! Binds `MOCK_BIND` (default `0.0.0.0:9291`); availability flips through
//! `POST /mock-control/availability?value=false`.

use ocp_mock_deepseek::MockDeepseek;

#[tokio::main]
async fn main() {
    let bind = std::env::var("MOCK_BIND").unwrap_or_else(|_| "0.0.0.0:9291".to_owned());
    let mock = MockDeepseek::spawn_on(&bind, Vec::new()).await;
    eprintln!("mock deepseek listening on {}", mock.url());
    std::future::pending::<()>().await;
}
