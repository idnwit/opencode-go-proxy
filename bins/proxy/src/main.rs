#![doc = include_str!("../README.md")]

use ocp_app::AppError;

#[tokio::main]
async fn main() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
    // Remote mode only: the three-service proxy holds no storage and no key
    // material configuration. The single-process in-process composition
    // stays available as the dev/test path inside `ocp-app`.
    let result = match ocp_app::ProxyBinConfig::from_env() {
        Ok(config) => ocp_app::run_proxy(config).await,
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        tracing::error!(code = error.code(), %error, "proxy exited");
        std::process::exit(match error {
            AppError::Config(_) => 2,
            AppError::Adapter(_) => 3,
            AppError::Serve(_) => 1,
        });
    }
}
