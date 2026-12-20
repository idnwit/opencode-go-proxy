//! Standalone mock opencode-go server for containerized dev deployments.
//! Binds `MOCK_BIND` (default `0.0.0.0:9290`); every key behaves validly.

use ocp_mock_opencode_go::MockUpstream;

#[tokio::main]
async fn main() {
    let bind = std::env::var("MOCK_BIND").unwrap_or_else(|_| "0.0.0.0:9290".to_owned());
    let mock = MockUpstream::spawn_on(&bind, Vec::new()).await;
    eprintln!("mock opencode-go listening on {}", mock.url());
    std::future::pending::<()>().await;
}
