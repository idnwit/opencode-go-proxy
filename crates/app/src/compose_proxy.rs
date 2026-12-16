//! Composition root of the proxy binary: the thin routing edge.
//!
//! `docs/architecture/04-three-service.md` process topology rule 2: the
//! proxy process holds no storage adapter at all — validation, usage
//! reporting, and the authoritative key set all cross the account service
//! internal API. This binary is remote-mode only; the single-process
//! in-process composition stays available as the dev/test path through
//! [`crate::build`].
//!
//! Runtime loops wired here:
//!
//! 1. **pool sync** — the authoritative key set and all key material arrive
//!    through `POST /internal/pool/sync`; before the first successful round
//!    the pool is empty and validation fails closed (spec rule 0). Key
//!    material therefore never appears in proxy configuration at all.
//! 2. **usage report** — the bounded retry queue of the remote sink.
//! 3. **upstream meter polling** — the proxy owns `/v1/usage` polling per key
//!    (pool-sync rule 6); snapshots feed selection directly and ride the
//!    sync report upstream. Default interval 60 seconds, see
//!    [`meter_poll::DEFAULT_METER_POLL_INTERVAL_SECS`].

use std::collections::HashMap;
use std::sync::Arc;

use ocp_edge_forward::{ClockFn, Forwarder, IdGenFn, SharedKeyMaterial};
use ocp_edge_http::{HttpConfig, HttpServer, inference_router};
use ocp_kernel_keypool::KeyPool;
use ocp_pipeline_transforms::IngressRewriteConfig;
use ocp_upstream_opencode_go::OpenCodeGoClient;

use crate::env::{optional, parse_bool, required};
use crate::meter_poll::{DEFAULT_METER_POLL_INTERVAL_SECS, spawn_meter_poll_loop};
use crate::pool_sync::spawn_pool_sync_loop;
use crate::shared_upstream::SharedUpstream;
use crate::system::{hex, now_unix_millis, secure_random_bytes};
use crate::{AppError, ProductionForwarder};

/// Meter-poll interval override in seconds.
pub const ENV_METER_POLL_INTERVAL_SECS: &str = "OCP_METER_POLL_INTERVAL_SECS";

/// Static configuration of the proxy binary.
pub struct ProxyBinConfig {
    edge_bind: String,
    upstream_base_url: String,
    user_agent: String,
    inject_include_usage: bool,
    account_url: String,
    service_token: ocp_internal_api::ServiceToken,
    sync_interval_secs: u64,
    meter_poll_interval_secs: u64,
}

impl ProxyBinConfig {
    /// Loads and validates configuration from caller-supplied pairs.
    ///
    /// Remote mode is not optional in this binary: the account service pair
    /// is required, and upstream key material is never accepted here — it
    /// enters exclusively through pool sync.
    pub fn from_pairs<I, K, V>(pairs: I) -> Result<Self, AppError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let vars: HashMap<String, String> = pairs
            .into_iter()
            .map(|(key, value)| (key.as_ref().to_owned(), value.as_ref().to_owned()))
            .collect();
        let edge_bind = optional(&vars, crate::config::ENV_EDGE_BIND, "127.0.0.1:8080");
        if !crate::validate::valid_bind(&edge_bind) {
            return Err(AppError::Config("invalid edge bind address"));
        }
        let upstream_base_url = optional(
            &vars,
            crate::config::ENV_UPSTREAM_BASE_URL,
            "https://opencode.ai/inference/go",
        );
        if !crate::validate::valid_service_url(&upstream_base_url) {
            return Err(AppError::Config("invalid upstream base url"));
        }
        let user_agent = optional(
            &vars,
            crate::config::ENV_USER_AGENT,
            "opencode-go-proxy/0.1",
        );
        let inject_include_usage = parse_bool(
            vars.get(crate::config::ENV_INJECT_INCLUDE_USAGE)
                .map(String::as_str),
            true,
        )?;
        let account_url = required(
            &vars,
            crate::config::ENV_ACCOUNT_SERVICE_URL,
            "missing account service url",
        )?;
        if !crate::validate::valid_service_url(&account_url) {
            return Err(AppError::Config("invalid account service url"));
        }
        let token_raw =
            crate::config::service_token_input(&vars, crate::config::ENV_SERVICE_TOKEN_PROXY)
                .ok_or(AppError::Config("missing service token"))?;
        let service_token = ocp_internal_api::ServiceToken::new(token_raw)
            .map_err(|_| AppError::Config("service token too short"))?;
        let sync_interval_secs = parse_interval(
            vars.get(crate::config::ENV_POOL_SYNC_INTERVAL_SECS),
            crate::config::DEFAULT_POOL_SYNC_INTERVAL_SECS,
        )?;
        let meter_poll_interval_secs = parse_interval(
            vars.get(ENV_METER_POLL_INTERVAL_SECS),
            DEFAULT_METER_POLL_INTERVAL_SECS,
        )?;
        Ok(Self {
            edge_bind,
            upstream_base_url,
            user_agent,
            inject_include_usage,
            account_url,
            service_token,
            sync_interval_secs,
            meter_poll_interval_secs,
        })
    }

    /// Loads configuration from the process environment.
    pub fn from_env() -> Result<Self, AppError> {
        let pairs = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)));
        Self::from_pairs(pairs)
    }

    /// Returns the edge listener bind address.
    pub fn edge_bind(&self) -> &str {
        &self.edge_bind
    }
}

fn parse_interval(raw: Option<&String>, default: u64) -> Result<u64, AppError> {
    match raw {
        Some(raw) => raw
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|value| *value >= 1)
            .ok_or(AppError::Config("invalid interval")),
        None => Ok(default),
    }
}

/// Wired proxy pieces before serving.
pub struct ProxyServices {
    edge: HttpServer,
    bind: String,
}

impl ProxyServices {
    /// Returns the inference edge server.
    pub fn edge(&self) -> &HttpServer {
        &self.edge
    }

    /// Returns the configured bind address.
    pub fn bind(&self) -> &str {
        &self.bind
    }
}

/// Builds the proxy composition without serving it.
///
/// Spawns the pool-sync and meter-poll loops on the current runtime. The
/// runtime pool boots empty per spec rule 0 — nothing seeds it before the
/// first sync round, so inference is rejected (fail closed) for at most one
/// sync round-trip; boot behavior is deliberately ordered sync-first so the
/// window is small.
pub async fn build_proxy(config: &ProxyBinConfig) -> Result<ProxyServices, AppError> {
    let client = ocp_internal_client::InternalClient::new(
        config.account_url.clone(),
        config.service_token.clone(),
    )
    .map_err(|_| AppError::Config("invalid account service configuration"))?;
    let material = SharedKeyMaterial::new();
    let upstream_config = ocp_upstream_opencode_go::OpenCodeGoConfig::new(
        config.upstream_base_url.clone(),
        config.user_agent.clone(),
    )
    .map_err(|_| AppError::Config("invalid upstream configuration"))?;
    let upstream = SharedUpstream::new(
        OpenCodeGoClient::new(upstream_config)
            .map_err(|_| AppError::Adapter("opencode-go client construction failed"))?,
    );
    let clock: ClockFn = Arc::new(now_unix_millis);
    let ids: IdGenFn = Arc::new(|| format!("ur-{}", hex(&secure_random_bytes())));
    let rewrite = IngressRewriteConfig::new(
        String::new(),
        config.user_agent.clone(),
        config.inject_include_usage,
    );
    let forwarder: ProductionForwarder = Forwarder::new(
        upstream,
        ocp_edge_forward::ValidateMode::Remote(ocp_internal_client::RemoteValidate::new(
            client.clone(),
        )),
        ocp_edge_forward::MaterialMode::Remote(material.clone()),
        KeyPool::new(vec![]),
        rewrite,
        clock,
        ids,
        ocp_internal_client::remote_usage_sink(client.clone()),
    );
    let forwarder = Arc::new(forwarder);
    let (first_sync_tx, first_sync_rx) = tokio::sync::watch::channel(false);
    spawn_pool_sync_loop(
        Arc::clone(&forwarder),
        client,
        material,
        config.sync_interval_secs,
        Arc::new(now_unix_millis),
        first_sync_tx,
    );
    spawn_meter_poll_loop(
        Arc::clone(&forwarder),
        config.meter_poll_interval_secs,
        first_sync_rx,
    );
    let open = ocp_edge_http::erase_inference!(Arc::clone(&forwarder));
    let edge_config = HttpConfig::new(config.edge_bind.clone())
        .map_err(|_| AppError::Config("invalid edge bind"))?;
    // Inference endpoints only: `04-three-service.md` crate impact — the
    // machine admin surface leaves the proxy edge entirely and lives on the
    // account service in the split composition.
    let edge = HttpServer::new(edge_config, inference_router(open));
    Ok(ProxyServices {
        edge,
        bind: config.edge_bind.clone(),
    })
}

/// Runs the proxy binary until ctrl-c.
pub async fn run_proxy(config: ProxyBinConfig) -> Result<(), AppError> {
    let services = build_proxy(&config).await?;
    drop(config);
    crate::serve::serve_single(
        services.edge().router(),
        services.bind().to_owned(),
        "proxy",
    )
    .await
}
