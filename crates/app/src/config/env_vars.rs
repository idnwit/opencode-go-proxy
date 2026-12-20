//! Environment variable names and default values for the binaries.

/// Inference edge listener address.
pub const ENV_EDGE_BIND: &str = "OCP_EDGE_BIND";
/// Combined console service listener address.
pub const ENV_CONSOLE_BIND: &str = "OCP_CONSOLE_BIND";
/// Console service base URL consumed by the proxy.
pub const ENV_CONSOLE_SERVICE_URL: &str = "OCP_CONSOLE_SERVICE_URL";
/// Public console origin used in Clerk redirect URLs.
pub const ENV_PUBLIC_BASE_URL: &str = "OCP_PUBLIC_BASE_URL";
/// Display-only proxy edge URL rendered on the integration guide page.
pub(crate) const ENV_EDGE_PUBLIC_URL: &str = "OCP_EDGE_PUBLIC_URL";
/// Full opencode-go service base URL.
pub const ENV_UPSTREAM_BASE_URL: &str = "OCP_UPSTREAM_BASE_URL";
/// DeepSeek upstream base URL override; defaults to the production endpoint
/// of `docs/specs/providers/02-deepseek.md`. Exists for test harnesses.
pub const ENV_DEEPSEEK_BASE_URL: &str = "OCP_DEEPSEEK_BASE_URL";
/// Local OpenAI-compatible upstream base URL override; defaults to loopback ninfer-rs.
pub const ENV_LOCAL_OPENAI_BASE_URL: &str = "OCP_LOCAL_OPENAI_BASE_URL";
/// Comma-separated opencode-go upstream key material.
pub const ENV_UPSTREAM_KEYS: &str = "OCP_UPSTREAM_KEYS";
/// Clerk publishable key encoding the frontend API host (`pk_test_...` / `pk_live_...`).
pub const ENV_CLERK_PUBLISHABLE_KEY: &str = "OCP_CLERK_PUBLISHABLE_KEY";
/// Clerk frontend API base URL override; JWKS is derived below it.
pub const ENV_CLERK_FRONTEND_API: &str = "OCP_CLERK_FRONTEND_API";
/// Clerk backend API base URL override.
pub const ENV_CLERK_BACKEND_API: &str = "OCP_CLERK_BACKEND_API";
/// Default Clerk backend API base URL.
pub const DEFAULT_CLERK_BACKEND_API: &str = "https://api.clerk.com/v1";
/// Clerk backend secret key.
pub const ENV_CLERK_SECRET_KEY: &str = "OCP_CLERK_SECRET_KEY";
/// Comma-separated emails receiving the bootstrap admin role.
pub const ENV_BOOTSTRAP_ADMIN_EMAILS: &str = "OCP_BOOTSTRAP_ADMIN_EMAILS";
/// Clerk-hosted sign-in URL override linked from the local splash page.
pub const ENV_CLERK_SIGN_IN_URL: &str = "OCP_CLERK_SIGN_IN_URL";
/// Proxy user-agent prefix sent upstream.
pub(crate) const ENV_USER_AGENT: &str = "OCP_USER_AGENT";
/// Whether to inject `stream_options.include_usage` when absent.
pub const ENV_INJECT_INCLUDE_USAGE: &str = "OCP_INJECT_INCLUDE_USAGE";
/// Dev-mode console sign-in email; skips Clerk verification entirely.
///
/// `docs/specs/console/01-identity.md` dev-mode rules: non-production only,
/// never combined with real Clerk config.
pub const ENV_DEV_AUTH_EMAIL: &str = "OCP_DEV_AUTH_EMAIL";
/// Static bearer token shared by the proxy and console service pair.
pub const ENV_SERVICE_TOKEN_PROXY: &str = "OCP_SERVICE_TOKEN_PROXY";
/// Pool-sync polling interval in seconds; defaults to 10 per the spec.
pub const ENV_POOL_SYNC_INTERVAL_SECS: &str = "OCP_POOL_SYNC_INTERVAL_SECS";
/// Upstream meter-polling interval in seconds.
pub const ENV_METER_POLL_INTERVAL_SECS: &str = "OCP_METER_POLL_INTERVAL_SECS";
/// Usage rollup flush interval in seconds; defaults to 60 per the spec.
pub const ENV_USAGE_ROLLUP_INTERVAL_SECS: &str = "OCP_USAGE_ROLLUP_INTERVAL_SECS";
/// Default usage rollup flush interval in seconds.
pub const DEFAULT_USAGE_ROLLUP_INTERVAL_SECS: u64 = 60;
/// Database URI owned by the console service (`sqlite:`, `postgres://`, `postgresql://`, `mysql://`).
pub const ENV_DATABASE_URL: &str = "OCP_DATABASE_URL";
/// Default console-service database URI.
pub const DEFAULT_DATABASE_URL: &str = "sqlite:ocp-account.sqlite";
/// Backward-compatible SQLite database path fallback owned by the console service.
pub const ENV_ACCOUNT_DB_PATH: &str = "OCP_ACCOUNT_DB_PATH";

/// Default pool-sync interval in seconds; `docs/specs/core/06-account-service.md`
/// pool-sync rule 1 — pool changes propagate within one interval.
pub const DEFAULT_POOL_SYNC_INTERVAL_SECS: u64 = 10;
/// Default console-service listener address.
pub const DEFAULT_CONSOLE_BIND: &str = "127.0.0.1:8081";
/// Default console-service base URL consumed by the proxy.
pub const DEFAULT_CONSOLE_SERVICE_URL: &str = "http://127.0.0.1:8081";
/// Default public console origin.
pub const DEFAULT_PUBLIC_BASE_URL: &str = "http://127.0.0.1:8081";
/// Default proxy edge listener.
pub const DEFAULT_EDGE_BIND: &str = "127.0.0.1:8080";
/// Default opencode-go upstream base URL.
pub const DEFAULT_UPSTREAM_BASE_URL: &str = "https://opencode.ai/inference/go";
/// Default proxy user-agent prefix.
pub const DEFAULT_USER_AGENT: &str = "opencode-go-proxy/0.1";
