//! Pool-key usage detail assembly (`/admin/pool/keys/{id}`).
//!
//! `docs/specs/console/04-usage-views.md` unified anatomy + pool-key quality
//! panel over the ops metric axis of `docs/specs/core/07-timeseries-metrics.md`.
//! The pool key reads ops metrics only — billing metrics never carry
//! `upstream_key_id`, so tokens, cache share, and cost do not exist here and
//! the view honestly omits them.
//!
//! Backend-normalization note: the SQL time-series backend collapses
//! `group_by = []` into a single stream while the in-memory backend keeps
//! per-series streams. Every query below therefore carries an explicit
//! non-empty `group_by`, where both backends agree, and cross-series
//! normalization happens here rather than in either backend.

use std::collections::BTreeMap;

use ocp_kernel_keypool::{DisableReason, KeyId, KeyLifecycle, UnixSeconds};
use ocp_metrics_engine::{Aggregation, TimeSeriesStream};
use ocp_storage_contract::{KeyPoolStore, TimeSeriesStore};

use crate::live_requests::LiveRequestLog;
use crate::period::Period;
use crate::pool::{PoolRuntime, effective_status};
use crate::pool_key_math::{
    MetricSpec, align_named, align_streams, eq_matcher, median, query, ratio, share_percent,
    stream_total, sum_streams,
};
use crate::requests::RequestRow;
use crate::{ConsoleError, ConsoleIdentity};

/// Requests metric: `upstream_key_id,provider,model,status` counter.
pub const METRIC_REQUESTS: &str = "ocp_upstream_requests_total";
/// Errors metric: `upstream_key_id,provider,error_class` counter.
pub const METRIC_ERRORS: &str = "ocp_upstream_errors_total";
/// Per-model 5xx metric: `upstream_key_id,provider,model` counter.
pub const METRIC_5XX: &str = "ocp_upstream_5xx_errors_total";
/// Failover metric: `upstream_key_id,provider,reason` counter.
pub const METRIC_FAILOVERS: &str = "ocp_failover_events_total";
/// TTFT histogram: `provider,model,upstream_key_id`.
pub const METRIC_TTFT: &str = "ocp_ttft_ms";
/// Quota-remaining gauge: `upstream_key_id,provider,window`.
pub const METRIC_QUOTA: &str = "ocp_upstream_quota_remaining";

/// One aligned multi-series chart: shared timestamps plus one aligned value
/// column per named series (`None` where the series has no point).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeriesChart {
    /// Sorted union of point timestamps in unix seconds.
    pub timestamps_unix: Vec<u64>,
    /// `(series name, aligned values)` in deterministic name order.
    pub series: Vec<(String, Vec<Option<f64>>)>,
}

/// KPI row of the pool-key screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PoolKeyKpis {
    /// Total upstream requests in the window.
    pub requests: u64,
    /// Key-level error rate `errors / requests` in the window, never
    /// model-filtered; `None` with zero traffic.
    pub error_rate: Option<f64>,
    /// Median per-key error rate across the fleet; `None` without fleet traffic.
    pub pool_median_error_rate: Option<f64>,
    /// `rate_limited`-class error incidents (upstream 429) in the window.
    pub rate_limit_incidents: u64,
    /// Failover events in the window.
    pub failovers: u64,
    /// This key's share of fleet request traffic in percent, never
    /// model-filtered.
    pub traffic_share_percent: Option<u8>,
}

/// One model-breakdown row.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyModelRow {
    /// Exact model id (`unknown` when the series carried none).
    pub model: String,
    /// Requests in the window.
    pub requests: u64,
    /// Per-model upstream 5xx errors in the window.
    pub upstream_5xx: u64,
    /// Share of the key's requests in percent.
    pub share_percent: u8,
}

/// The assembled pool-key usage detail view.
pub struct PoolKeyUsageView {
    /// Opaque key id (never key material).
    pub key_id: String,
    /// Masked display form of the credential.
    pub masked: String,
    /// Key creation time in unix seconds.
    pub added_at_unix: u64,
    /// Runtime lifecycle at render time.
    pub lifecycle: KeyLifecycle,
    /// Remaining cooldown seconds when cooling.
    pub cooldown_remaining_secs: Option<u64>,
    /// Why the key is disabled, when it is.
    pub disabled_reason: Option<DisableReason>,
    /// Live sticky-session count.
    pub sticky_sessions: usize,
    /// Selected period.
    pub period: Period,
    /// Effective model filter (clamped to models present in the key's series).
    pub model_filter: Option<String>,
    /// Models present in the key's request series, sorted.
    pub models_present: Vec<String>,
    /// Provider id discovered from the key's own series, when any data exists.
    pub provider: Option<String>,
    /// Whether any ops data exists for this key in the window.
    pub has_ops_data: bool,
    /// KPI row values.
    pub kpis: PoolKeyKpis,
    /// Traffic-over-time chart: requests per model per bucket.
    pub traffic: SeriesChart,
    /// Per-model breakdown rows ranked by requests.
    pub model_rows: Vec<KeyModelRow>,
    /// Errors-over-time chart split by `error_class` (never model-filtered —
    /// the label does not exist on key-level error series).
    pub errors_by_class: SeriesChart,
    /// TTFT quantile chart: `key p50`, `key p95`, `pool p50` series.
    pub ttft: SeriesChart,
    /// Latest quota-window level fractions `(window, 0..=1)` in the window.
    pub quota_windows: Vec<(String, f64)>,
    /// Newest live requests routed through this key.
    pub recent: Vec<RequestRow>,
    /// Priced-model catalog entries reported for this key: display data of
    /// `docs/specs/core/08-provider-routing.md`, empty when unreported.
    pub priced_models: Vec<ocp_upstream_contract::PricedModel>,
    /// Latest upstream availability observation (balance/availability
    /// providers); `None` when never reported.
    pub availability: Option<ocp_kernel_keypool::AvailabilitySnapshot>,
    /// Whether the key's provider declares balance support: the difference
    /// between "not supported" and "not yet observed" on screen.
    pub supports_balance: bool,
    /// Render clock in unix seconds, for staleness and observation age.
    pub now_unix: u64,
}

/// Subject and scan parameters of one pool-key usage assembly.
pub struct PoolKeyUsageRequest {
    /// Opaque upstream key id.
    pub key: KeyId,
    /// Selected period.
    pub period: Period,
    /// Optional model filter (clamped to the key's catalog).
    pub model: Option<String>,
    /// Whether the key's provider declares balance support: resolved by the
    /// caller from the provider catalog, rendered as the difference between
    /// "not supported" and "not yet observed".
    pub supports_balance: bool,
}

/// Derives the KPI row. Only `requests` follows the model filter: error
/// counters and fleet totals carry no model dimension, so the rates divide
/// by the key's unfiltered request total.
fn derive_kpis(
    filtered_total: f64,
    key_total: f64,
    error_streams: &[TimeSeriesStream],
    failover_streams: &[TimeSeriesStream],
    fleet_requests: &[TimeSeriesStream],
    fleet_errors: &[TimeSeriesStream],
) -> PoolKeyKpis {
    let per_key_rates: Vec<f64> = fleet_requests
        .iter()
        .filter_map(|requests| {
            let key_id = requests.labels.get("upstream_key_id")?;
            let errors = fleet_errors
                .iter()
                .find(|stream| stream.labels.get("upstream_key_id") == Some(key_id));
            ratio(errors.map_or(0.0, stream_total), stream_total(requests))
        })
        .collect();
    PoolKeyKpis {
        requests: filtered_total as u64,
        error_rate: ratio(sum_streams(error_streams), key_total),
        pool_median_error_rate: median(&per_key_rates),
        rate_limit_incidents: error_streams
            .iter()
            .filter(|stream| stream.labels.get("error_class") == Some("rate_limited"))
            .map(stream_total)
            .sum::<f64>() as u64,
        failovers: sum_streams(failover_streams) as u64,
        traffic_share_percent: share_percent(key_total, sum_streams(fleet_requests)),
    }
}

/// Assembles the pool-key usage detail; admin only.
///
/// Unknown keys are `NotFound`. A key whose first activity has not yet
/// crossed a sync round renders with `has_ops_data = false` and honest empty
/// charts rather than an error (`04-usage-views.md` pool-key rule 5: the UI
/// never fabricates history).
pub(crate) async fn assemble<S, T>(
    storage: &S,
    ts: &T,
    pool: &dyn PoolRuntime,
    live: &dyn LiveRequestLog,
    identity: &ConsoleIdentity,
    request: &PoolKeyUsageRequest,
    now: UnixSeconds,
) -> Result<PoolKeyUsageView, ConsoleError>
where
    S: KeyPoolStore,
    T: TimeSeriesStore,
{
    if identity.role() != ocp_kernel_accounts::Role::Admin {
        return Err(ConsoleError::Forbidden);
    }
    let key = &request.key;
    let period = request.period;
    let model_filter = request.model.clone();
    let records = storage
        .list_upstream_keys()
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let Some(record) = records.iter().find(|record| record.id() == key) else {
        return Err(ConsoleError::NotFound);
    };

    let (from_ms, to_ms) = period.window_ms(now);
    let from_s = from_ms / 1_000;
    let to_s = (to_ms / 1_000).max(from_s + 1);
    let key_matcher = eq_matcher("upstream_key_id", key.as_str());

    // Traffic per model (unfiltered: the model filter is applied in-memory
    // so `models_present` always reflects the key's full catalog).
    let requests_streams = query(
        ts,
        &MetricSpec::new(
            METRIC_REQUESTS,
            vec![key_matcher.clone()],
            &["model"],
            Aggregation::Sum,
        ),
        from_s,
        to_s,
    )
    .await?;
    let fleet_requests = query(
        ts,
        &MetricSpec::new(
            METRIC_REQUESTS,
            Vec::new(),
            &["upstream_key_id"],
            Aggregation::Sum,
        ),
        from_s,
        to_s,
    )
    .await?;
    let error_streams = query(
        ts,
        &MetricSpec::new(
            METRIC_ERRORS,
            vec![key_matcher.clone()],
            &["error_class"],
            Aggregation::Sum,
        ),
        from_s,
        to_s,
    )
    .await?;
    let fleet_errors = query(
        ts,
        &MetricSpec::new(
            METRIC_ERRORS,
            Vec::new(),
            &["upstream_key_id"],
            Aggregation::Sum,
        ),
        from_s,
        to_s,
    )
    .await?;
    let failover_streams = query(
        ts,
        &MetricSpec::new(
            METRIC_FAILOVERS,
            vec![key_matcher.clone()],
            &["reason"],
            Aggregation::Sum,
        ),
        from_s,
        to_s,
    )
    .await?;
    let five_xx_streams = query(
        ts,
        &MetricSpec::new(
            METRIC_5XX,
            vec![key_matcher.clone()],
            &["model"],
            Aggregation::Sum,
        ),
        from_s,
        to_s,
    )
    .await?;

    let mut models_present: Vec<String> = requests_streams
        .iter()
        .map(|stream| stream.labels.get("model").unwrap_or("unknown").to_owned())
        .collect();
    models_present.sort();
    models_present.dedup();
    // Catalog-bounded filter (`04-usage-views.md` anatomy rule: model filter
    // is bounded by what the subject actually serves); an out-of-catalog
    // value clamps to no filter rather than rendering an empty lie.
    let model_filter = model_filter.filter(|model| models_present.contains(model));

    let filtered_requests: Vec<TimeSeriesStream> = requests_streams
        .iter()
        .filter(|stream| {
            model_filter
                .as_deref()
                .is_none_or(|model| stream.labels.get("model") == Some(model))
        })
        .cloned()
        .collect();

    // TTFT quantiles. The key's provider is discovered from its own ttft
    // series (group_by projects the label on both backends); the pool
    // reference then matches on that provider only. The backend merges all
    // histograms of the group into one per bucket before estimating, so the
    // pool reference is the proper pooled quantile — not a median of
    // medians — which is the mathematically honest cheap option.
    let mut ttft_matchers = vec![key_matcher.clone()];
    if let Some(model) = &model_filter {
        ttft_matchers.push(eq_matcher("model", model));
    }
    let key_p50 = query(
        ts,
        &MetricSpec::new(
            METRIC_TTFT,
            ttft_matchers.clone(),
            &["provider"],
            Aggregation::Quantile(0.5),
        ),
        from_s,
        to_s,
    )
    .await?;
    let key_p95 = query(
        ts,
        &MetricSpec::new(
            METRIC_TTFT,
            ttft_matchers,
            &["provider"],
            Aggregation::Quantile(0.95),
        ),
        from_s,
        to_s,
    )
    .await?;
    let provider = key_p50
        .first()
        .and_then(|stream| stream.labels.get("provider"))
        .map(str::to_owned);
    let pool_p50 = match &provider {
        Some(provider) => {
            let mut matchers = vec![eq_matcher("provider", provider)];
            if let Some(model) = &model_filter {
                matchers.push(eq_matcher("model", model));
            }
            query(
                ts,
                &MetricSpec::new(
                    METRIC_TTFT,
                    matchers,
                    &["provider"],
                    Aggregation::Quantile(0.5),
                ),
                from_s,
                to_s,
            )
            .await?
        }
        None => Vec::new(),
    };

    let quota_streams = query(
        ts,
        &MetricSpec::new(
            METRIC_QUOTA,
            vec![key_matcher.clone()],
            &["window"],
            Aggregation::Avg,
        ),
        from_s,
        to_s,
    )
    .await?;

    // ---- derivation (pure math over the normalized streams) ----

    let requests_total = sum_streams(&filtered_requests);
    let errors_total = sum_streams(&error_streams);
    let kpis = derive_kpis(
        requests_total,
        sum_streams(&requests_streams),
        &error_streams,
        &failover_streams,
        &fleet_requests,
        &fleet_errors,
    );

    let five_xx_by_model: BTreeMap<String, f64> = five_xx_streams
        .iter()
        .map(|stream| {
            (
                stream.labels.get("model").unwrap_or("unknown").to_owned(),
                stream_total(stream),
            )
        })
        .collect();
    let mut model_rows: Vec<KeyModelRow> = filtered_requests
        .iter()
        .map(|stream| {
            let model = stream.labels.get("model").unwrap_or("unknown").to_owned();
            let total = stream_total(stream);
            KeyModelRow {
                upstream_5xx: five_xx_by_model.get(&model).copied().unwrap_or(0.0) as u64,
                requests: total as u64,
                share_percent: share_percent(total, requests_total).unwrap_or(0),
                model,
            }
        })
        .collect();
    model_rows.sort_by_key(|row| std::cmp::Reverse(row.requests));

    // The ttft chart aligns the three quantile streams under legend names;
    // pool and key share the provider-projected label, so naming happens here
    // rather than through the label-keyed alignment.
    let ttft = align_named(&[
        ("key p50", key_p50.first()),
        ("key p95", key_p95.first()),
        ("pool p50", pool_p50.first()),
    ]);

    let mut quota_windows: Vec<(String, f64)> = quota_streams
        .iter()
        .filter_map(|stream| {
            let window = stream.labels.get("window")?.to_owned();
            let latest = stream.points.last().map(|point| point.value)?;
            Some((window, latest.clamp(0.0, 1.0)))
        })
        .collect();
    quota_windows.sort_by(|a, b| a.0.cmp(&b.0));

    let statuses = pool.statuses(now);
    let runtime = statuses.iter().find(|status| status.key_id() == key);
    // The pool list's rule: stored enablement wins over last-known reports.
    let status = effective_status(record, runtime, now, pool.last_known());

    let recent: Vec<RequestRow> = live
        .recent_for_key(key, 10)
        .iter()
        .map(|entry| RequestRow::from_live(entry, None))
        .collect();

    let has_ops_data = requests_total > 0.0
        || errors_total > 0.0
        || !key_p50.is_empty()
        || !quota_windows.is_empty();

    Ok(PoolKeyUsageView {
        key_id: key.as_str().to_owned(),
        masked: crate::pool::mask_upstream_key(record.secret().expose()),
        added_at_unix: record.created_at_unix(),
        lifecycle: status.lifecycle(),
        cooldown_remaining_secs: status
            .cooldown_until_unix()
            .map(|until| until.saturating_sub(now)),
        disabled_reason: status.disabled_reason(),
        sticky_sessions: status.sticky_sessions(),
        period,
        model_filter,
        models_present,
        provider,
        has_ops_data,
        kpis,
        traffic: align_streams(&filtered_requests, "model"),
        model_rows,
        errors_by_class: align_streams(&error_streams, "error_class"),
        ttft,
        quota_windows,
        recent,
        priced_models: pool.priced_models(key),
        availability: status.meters().availability().cloned(),
        supports_balance: request.supports_balance,
        now_unix: now,
    })
}
