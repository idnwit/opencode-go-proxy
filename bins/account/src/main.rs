#![doc = include_str!("../README.md")]

use ocp_app::AppError;

#[tokio::main]
async fn main() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
    let result = match ocp_app::AccountBinConfig::from_env() {
        Ok(config) => ocp_app::run_account(config).await,
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        tracing::error!(code = error.code(), %error, "account service exited");
        std::process::exit(match error {
            AppError::Config(_) => 2,
            AppError::Adapter(_) => 3,
            AppError::Serve(_) => 1,
        });
    }
}
