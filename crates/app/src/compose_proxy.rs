//! Composition root of the proxy binary: the thin routing edge.
//!
//! `docs/architecture/03-two-binary.md` process topology rule 2: the proxy
//! process holds no storage adapter at all — validation, usage reporting,
//! and the authoritative key set all cross the console service `/proxy/*`
//! API. This binary is remote-mode only; the single-process in-process
//! composition stays available as the dev/test path through [`crate::build`].
//!
//! Runtime loops wired here:
//!
//! 1. **pool sync** — the authoritative key set and all key material arrive
//!    through `POST /proxy/pool/sync`; before the first successful round
//!    the pool is empty and validation fails closed (spec rule 0). Key
//!    material therefore never appears in proxy configuration at all.
//! 2. **usage report** — the bounded retry queue of the remote sink.
//! 3. **upstream meter polling** — the proxy owns `/v1/usage` polling per key
//!    (pool-sync rule 6); snapshots feed selection directly and ride the
//!    sync report upstream. Default interval 60 seconds, see
//!    [`meter_poll::DEFAULT_METER_POLL_INTERVAL_SECS`].

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use ocp_edge_forward::{
    ClockFn, Forwarder, IdGenFn, ProviderRouter, SharedAliases, SharedKeyMaterial,
};
use ocp_edge_http::{HttpConfig, HttpServer, inference_router};
use ocp_kernel_keypool::KeyPool;
use ocp_pipeline_transforms::{IngressRewriteConfig, SharedUsageExtension};
use ocp_upstream_deepseek::{DeepSeekClient, DeepSeekConfig, DeepSeekUsageExtension};
use ocp_upstream_local_openai::{LocalOpenAiClient, LocalOpenAiConfig, LocalOpenAiUsageExtension};
use ocp_upstream_opencode_go::OpenCodeGoClient;

use crate::config::{
    DEFAULT_CONSOLE_SERVICE_URL, DEFAULT_EDGE_BIND, DEFAULT_POOL_SYNC_INTERVAL_SECS,
    DEFAULT_UPSTREAM_BASE_URL, DEFAULT_USAGE_ROLLUP_INTERVAL_SECS, DEFAULT_USER_AGENT,
    ENV_CONSOLE_SERVICE_URL, ENV_DEEPSEEK_BASE_URL, ENV_EDGE_BIND, ENV_INJECT_INCLUDE_USAGE,
    ENV_LOCAL_OPENAI_BASE_URL, ENV_METER_POLL_INTERVAL_SECS, ENV_POOL_SYNC_INTERVAL_SECS,
    ENV_UPSTREAM_BASE_URL, ENV_USAGE_ROLLUP_INTERVAL_SECS, ENV_USER_AGENT, collect,
    parse_service_token,
};
use crate::env::{optional, parse_bool};
use crate::meter_poll::{DEFAULT_METER_POLL_INTERVAL_SECS, spawn_meter_poll_loop};
use crate::pool_sync::spawn_pool_sync_loop;
use crate::provider_registry::ProviderAssemblyConfig;
use crate::shared_upstream::{
    PROVIDER_DEEPSEEK, PROVIDER_LOCAL_OPENAI, PROVIDER_OPENCODE_GO, SharedUpstream,
};
use crate::system::{hex, now_unix_millis, secure_random_bytes};
use crate::usage_rollup::UsageRollupLoop;
use crate::{AppError, ProductionForwarder};

/// Static configuration of the proxy binary.
pub struct ProxyBinConfig {
    edge_bind: String,
    upstream_base_url: String,
    deepseek_base_url: String,
    local_openai_base_url: String,
    user_agent: String,
    inject_include_usage: bool,
    console_url: String,
    service_token: ocp_internal_api::ServiceToken,
    sync_interval_secs: u64,
    meter_poll_interval_secs: u64,
    usage_rollup_interval_secs: u64,
}

impl fmt::Debug for ProxyBinConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyBinConfig")
            .field("edge_bind", &self.edge_bind)
            .field("console_url", &self.console_url)
            .finish_non_exhaustive()
    }
}

impl ProxyBinConfig {
    /// Loads and validates configuration from caller-supplied pairs.
    ///
    /// Remote mode is not optional in this binary: the console service pair
    /// is required, and upstream key material is never accepted here — it
    /// enters exclusively through pool sync.
    pub fn from_pairs<I, K, V>(pairs: I) -> Result<Self, AppError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let vars = collect(pairs);
        let edge_bind = optional(&vars, ENV_EDGE_BIND, DEFAULT_EDGE_BIND);
        if !crate::validate::valid_bind(&edge_bind) {
            return Err(AppError::Config("invalid edge bind address"));
        }
        let (upstream_base_url, deepseek_base_url, local_openai_base_url) =
            provider_base_urls(&vars)?;
        let user_agent = optional(&vars, ENV_USER_AGENT, DEFAULT_USER_AGENT);
        let inject_include_usage =
            parse_bool(vars.get(ENV_INJECT_INCLUDE_USAGE).map(String::as_str), true)?;
        let console_url = optional(&vars, ENV_CONSOLE_SERVICE_URL, DEFAULT_CONSOLE_SERVICE_URL);
        if !crate::validate::valid_service_url(&console_url) {
            return Err(AppError::Config("invalid console service url"));
        }
        let service_token = parse_service_token(&vars)?;
        let sync_interval_secs = parse_interval(
            vars.get(ENV_POOL_SYNC_INTERVAL_SECS),
            DEFAULT_POOL_SYNC_INTERVAL_SECS,
        )?;
        let meter_poll_interval_secs = parse_interval(
            vars.get(ENV_METER_POLL_INTERVAL_SECS),
            DEFAULT_METER_POLL_INTERVAL_SECS,
        )?;
        let usage_rollup_interval_secs = parse_interval(
            vars.get(ENV_USAGE_ROLLUP_INTERVAL_SECS),
            DEFAULT_USAGE_ROLLUP_INTERVAL_SECS,
        )?;
        Ok(Self {
            edge_bind,
            upstream_base_url,
            deepseek_base_url,
            local_openai_base_url,
            user_agent,
            inject_include_usage,
            console_url,
            service_token,
            sync_interval_secs,
            meter_poll_interval_secs,
            usage_rollup_interval_secs,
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

    /// Returns the console service base URL.
    pub fn console_url(&self) -> &str {
        &self.console_url
    }
}

fn provider_base_urls(
    vars: &std::collections::HashMap<String, String>,
) -> Result<(String, String, String), AppError> {
    let upstream = optional(vars, ENV_UPSTREAM_BASE_URL, DEFAULT_UPSTREAM_BASE_URL);
    if !crate::validate::valid_service_url(&upstream) {
        return Err(AppError::Config("invalid upstream base url"));
    }
    let deepseek = optional(
        vars,
        ENV_DEEPSEEK_BASE_URL,
        DeepSeekConfig::DEFAULT_BASE_URL,
    );
    if !crate::validate::valid_service_url(&deepseek) {
        return Err(AppError::Config("invalid deepseek base url"));
    }
    let local = optional(
        vars,
        ENV_LOCAL_OPENAI_BASE_URL,
        LocalOpenAiConfig::DEFAULT_BASE_URL,
    );
    if !crate::validate::valid_service_url(&local) {
        return Err(AppError::Config("invalid local openai base url"));
    }
    Ok((upstream, deepseek, local))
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
    usage_rollup: UsageRollupLoop,
}

impl ProxyServices {
    /// Returns the inference edge server.
    pub fn edge(&self) -> &HttpServer {
        &self.edge
    }

    /// Returns the configured bind address.
    pub(crate) fn bind(&self) -> &str {
        &self.bind
    }

    /// Delivers the usage metered so far; call after serving ended.
    async fn shutdown(self) {
        self.usage_rollup.shutdown().await;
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
        config.console_url.clone(),
        config.service_token.clone(),
    )
    .map_err(|_| AppError::Config("invalid console service configuration"))?;
    let material = SharedKeyMaterial::new();
    let aliases = SharedAliases::new();
    let rollup_accumulator = Arc::new(ocp_internal_client::UsageRollupAccumulator::new());
    let forwarders = build_forwarders(config, &client, &material, &rollup_accumulator)?;
    let mut router = ProviderRouter::new().with_aliases(aliases.clone());
    for (provider, forwarder) in &forwarders {
        router = router.with_provider(provider, Arc::clone(forwarder));
    }
    let (first_sync_tx, first_sync_rx) = tokio::sync::watch::channel(false);
    let usage_rollup = UsageRollupLoop::spawn(
        ocp_internal_client::UsageRollupFlusher::new(client.clone(), rollup_accumulator),
        Duration::from_secs(config.usage_rollup_interval_secs),
    );
    spawn_pool_sync_loop(
        forwarders.clone(),
        client,
        material,
        aliases,
        config.sync_interval_secs,
        Arc::new(now_unix_millis),
        first_sync_tx,
        ProviderAssemblyConfig {
            opencode_base_url: config.upstream_base_url.clone(),
            deepseek_base_url: config.deepseek_base_url.clone(),
            local_openai_base_url: config.local_openai_base_url.clone(),
            user_agent: config.user_agent.clone(),
        },
    );
    for (_, forwarder) in forwarders {
        spawn_meter_poll_loop(
            forwarder,
            config.meter_poll_interval_secs,
            first_sync_rx.clone(),
        );
    }
    let router = Arc::new(router);
    let edge_config = HttpConfig::new(config.edge_bind.clone())
        .map_err(|_| AppError::Config("invalid edge bind"))?;
    // Inference endpoints only: admin actions live in the console htmx UI
    // under `/admin/*`; the proxy edge carries no admin surface.
    let edge = HttpServer::new(edge_config, inference_router(router));
    Ok(ProxyServices {
        edge,
        bind: config.edge_bind.clone(),
        usage_rollup,
    })
}

/// Constructs the boot opencode-go upstream handle. Per-key clients replace
/// it at the first pool sync; this only seeds the partition shape.
fn boot_opencode_upstream(config: &ProxyBinConfig) -> Result<SharedUpstream, AppError> {
    let upstream_config = ocp_upstream_opencode_go::OpenCodeGoConfig::new(
        config.upstream_base_url.clone(),
        config.user_agent.clone(),
    )
    .map_err(|_| AppError::Config("invalid upstream configuration"))?;
    Ok(SharedUpstream::from_opencode_go(
        OpenCodeGoClient::new(upstream_config)
            .map_err(|_| AppError::Adapter("opencode-go client construction failed"))?,
    ))
}

/// Constructs the boot DeepSeek upstream handle on the published rate card;
/// per-key merged price lists replace it at the first pool sync.
fn boot_deepseek_upstream(config: &ProxyBinConfig) -> Result<SharedUpstream, AppError> {
    let deepseek_config =
        DeepSeekConfig::new(config.deepseek_base_url.clone(), config.user_agent.clone())
            .map_err(|_| AppError::Config("invalid deepseek configuration"))?;
    Ok(SharedUpstream::from_deepseek(
        DeepSeekClient::new(
            deepseek_config,
            ocp_upstream_deepseek::PriceList::published(),
        )
        .map_err(|_| AppError::Adapter("deepseek client construction failed"))?,
    ))
}

/// Constructs the boot local-openai upstream handle. Per-key base URLs replace
/// it at the first pool sync; the placeholder boot value only seeds the partition.
fn boot_local_openai_upstream(config: &ProxyBinConfig) -> Result<SharedUpstream, AppError> {
    let local_config = LocalOpenAiConfig::new(
        config.local_openai_base_url.clone(),
        config.user_agent.clone(),
    )
    .map_err(|_| AppError::Config("invalid local openai configuration"))?;
    Ok(SharedUpstream::from_local_openai(
        LocalOpenAiClient::new(local_config)
            .map_err(|_| AppError::Adapter("local-openai client construction failed"))?,
    ))
}

fn build_forwarders(
    config: &ProxyBinConfig,
    client: &ocp_internal_client::InternalClient,
    material: &SharedKeyMaterial,
    rollup_accumulator: &Arc<ocp_internal_client::UsageRollupAccumulator>,
) -> Result<Vec<(String, Arc<ProductionForwarder>)>, AppError> {
    // docs/architecture/07-provider-plugging.md: one forwarder per provider
    // partition, each with its own pool, usage extension, and upstream
    // client; the router owns only strict alias-target dispatch.
    let opencode = provider_forwarder(
        config,
        client,
        material,
        rollup_accumulator,
        boot_opencode_upstream(config)?,
        Some(Arc::new(ocp_upstream_opencode_go::OpenCodeGoUsageExtension)),
        PROVIDER_OPENCODE_GO,
    );
    let deepseek = provider_forwarder(
        config,
        client,
        material,
        rollup_accumulator,
        boot_deepseek_upstream(config)?,
        Some(Arc::new(DeepSeekUsageExtension::with_published_prices(
            Arc::new(|| now_unix_millis() / 1000),
        ))),
        PROVIDER_DEEPSEEK,
    );
    let local_openai = provider_forwarder(
        config,
        client,
        material,
        rollup_accumulator,
        boot_local_openai_upstream(config)?,
        Some(Arc::new(LocalOpenAiUsageExtension)),
        PROVIDER_LOCAL_OPENAI,
    );
    Ok(vec![
        (PROVIDER_OPENCODE_GO.to_owned(), opencode),
        (PROVIDER_DEEPSEEK.to_owned(), deepseek),
        (PROVIDER_LOCAL_OPENAI.to_owned(), local_openai),
    ])
}

#[allow(
    clippy::too_many_arguments,
    reason = "composition inputs travel together once"
)]
fn provider_forwarder(
    config: &ProxyBinConfig,
    client: &ocp_internal_client::InternalClient,
    material: &SharedKeyMaterial,
    rollup_accumulator: &Arc<ocp_internal_client::UsageRollupAccumulator>,
    upstream: SharedUpstream,
    extension: Option<SharedUsageExtension>,
    provider: &'static str,
) -> Arc<ProductionForwarder> {
    Arc::new(
        wire_forwarder(
            config,
            client,
            material.clone(),
            upstream,
            extension,
            Arc::clone(rollup_accumulator),
            stream_usage_injection(provider),
        )
        .with_provider(provider),
    )
}

/// Reads one provider's declared stream-usage-injection capability from the
/// static catalog; an unknown provider never injects.
fn stream_usage_injection(provider: &str) -> bool {
    use ocp_upstream_contract::ProviderCatalog;
    crate::provider_registry::StaticProviderCatalog
        .definitions()
        .into_iter()
        .find(|definition| definition.id == provider)
        .is_some_and(|definition| definition.stream_usage_injection)
}

/// Wires the runtime forwarder: remote validation, remote key material, an
/// empty boot pool (spec rule 0), and the rollup-backed usage sink.
fn wire_forwarder(
    config: &ProxyBinConfig,
    client: &ocp_internal_client::InternalClient,
    material: SharedKeyMaterial,
    upstream: SharedUpstream,
    usage_extension: Option<SharedUsageExtension>,
    rollup_accumulator: Arc<ocp_internal_client::UsageRollupAccumulator>,
    stream_usage_injection: bool,
) -> ProductionForwarder {
    let clock: ClockFn = Arc::new(now_unix_millis);
    let ids: IdGenFn = Arc::new(|| format!("ur-{}", hex(&secure_random_bytes())));
    // Injection is the provider-declared capability of
    // docs/specs/core/08-provider-routing.md; the env flag remains a
    // deployment escape hatch and can only further disable it.
    let rewrite = IngressRewriteConfig::new(
        String::new(),
        config.user_agent.clone(),
        config.inject_include_usage && stream_usage_injection,
    );
    Forwarder::new(
        upstream,
        ocp_edge_forward::ValidateMode::Remote(ocp_internal_client::RemoteValidate::new(
            client.clone(),
        )),
        ocp_edge_forward::MaterialMode::Remote(material),
        KeyPool::new(vec![]),
        rewrite,
        usage_extension,
        clock,
        ids,
        ocp_internal_client::remote_usage_sink_with_rollup(client.clone(), rollup_accumulator),
    )
}

/// Runs the proxy binary until ctrl-c or SIGTERM, then flushes usage.
pub async fn run_proxy(config: ProxyBinConfig) -> Result<(), AppError> {
    let services = build_proxy(&config).await?;
    drop(config);
    let served = crate::serve::serve_single(
        services.edge().router(),
        services.bind().to_owned(),
        "proxy",
    )
    .await;
    services.shutdown().await;
    served
}
