#![doc = include_str!("../README.md")]

use ocp_app::AppError;

#[tokio::main]
async fn main() {
    init_tracing();
    report_fatal(run().await);
}

async fn run() -> Result<(), AppError> {
    let config = ocp_app::ConsoleBinConfig::from_env()?;
    ocp_app::run_console(config).await
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// Reports a fatal boot or serve error and exits with the class-coded
/// status: configuration 2, adapter 3, serve 1.
fn report_fatal(result: Result<(), AppError>) {
    if let Err(error) = result {
        tracing::error!(code = error.code(), %error, "console exited");
        std::process::exit(exit_code(&error));
    }
}

fn exit_code(error: &AppError) -> i32 {
    match error {
        AppError::Config(_) => 2,
        AppError::Adapter(_) => 3,
        AppError::Serve(_) => 1,
    }
}
