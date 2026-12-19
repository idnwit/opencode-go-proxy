//! Downstream-token usage detail assembly (`/tokens/{id}`).
//!
//! `docs/specs/console/04-usage-views.md` unified anatomy: one screen serves
//! every usage subject. The token screen answers "which machine or harness
//! is burning the owner's quota" — rule 4 deliberately omits quota progress
//! (quota belongs to the member, not the credential) and instead shows the
//! token's share of the owner's usage for the period.
//!
//! Data sources, honestly separated:
//! - KPI totals and share-of-owner come from billing rollups
//!   (`UsageGroup::DownstreamKey` scoped to the owner), the proven durable
//!   read path.
//! - The traffic chart and per-model request breakdown come from the
//!   minute-grain timeseries counters (`ocp_requests_total` carries
//!   `downstream_key_id` + `model` labels), because rollups cannot group
//!   key x model and day-grain cannot resolve sub-day traffic.
//!
//! NOTE(spec-gap): the anatomy's per-model token/cache/cost split and the
//! requests/tokens/cost chart toggle are not queryable for one token today:
//! the usage contract exposes no key x model grouping, and `ocp_tokens_total`
//! / `ocp_cost_micro_usd_total` carry no `downstream_key_id` label. The
//! breakdown table states this rather than implying a split that does not
//! exist. `TBD: key x model rollup grouping or key labels on token series.`

use std::collections::BTreeMap;

use ocp_kernel_accounts::{DownstreamKeyId, Role, UserId};
use ocp_metrics_engine::{Aggregation, LabelMatcher};
use ocp_storage_contract::{AccountStore, TimeSeriesStore, UsageGroup, UsageQuery, UsageStore};

use crate::dashboard::{Totals, headline_totals};
use crate::live_requests::LiveRequestLog;
use crate::period::Period;
use crate::requests::RequestRow;
use crate::{ConsoleError, ConsoleIdentity, tokens};

/// Requests-over-time series aligned columnar for chart rendering.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrafficSeries {
    /// Bucket start timestamps in unix seconds, ascending.
    pub timestamps: Vec<i64>,
    /// Model labels in ranked order (total requests desc, then name).
    pub labels: Vec<String>,
    /// Per-model values aligned to `timestamps` (`None` = no data bucket).
    pub series: Vec<Vec<Option<f64>>>,
    /// Bucket width in seconds of the queried resolution tier.
    pub bucket_secs: u64,
}

/// One per-model breakdown row. Only request counts are key-scoped exact;
/// token and cost split is not queryable (module docs).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenModelRow {
    /// Exact model id.
    pub model: String,
    /// Key-scoped requests in the window from timeseries counters.
    pub requests: u64,
    /// Share of the token's model-attributed requests in percent.
    pub share_percent: u8,
}

/// Token usage detail view data.
pub struct TokenUsageView {
    /// Selected period.
    pub period: Period,
    /// Active model filter, when present.
    pub model_filter: Option<String>,
    /// Token id string.
    pub token_id: String,
    /// Member-chosen token name.
    pub token_name: String,
    /// Masked display form of the token.
    pub masked: String,
    /// Creation time in unix seconds.
    pub created_at_unix: u64,
    /// Last-use time in unix seconds when known.
    pub last_used_at_unix: Option<u64>,
    /// Whether the token is active.
    pub active: bool,
    /// Whether request-body tracing is enabled.
    pub trace_enabled: bool,
    /// Owner display label: `you` for the requesting member, else the
    /// member display name falling back to the user id (admin views).
    pub owner_label: String,
    /// Headline rollup totals for this token in the window.
    pub totals: Totals,
    /// Token share of the owner's period tokens in percent (`None` when the
    /// owner has zero usage in the window).
    pub share_of_owner_percent: Option<u8>,
    /// Models observed on this token in the window, ranked by requests.
    pub models_available: Vec<String>,
    /// Traffic-over-time series, already model-filtered.
    pub traffic: TrafficSeries,
    /// Per-model request breakdown, already model-filtered.
    pub breakdown: Vec<TokenModelRow>,
    /// Newest live requests for this token.
    pub recent: Vec<RequestRow>,
}

/// Owned token facts extracted during ownership resolution.
struct TokenFacts {
    name: String,
    masked: String,
    created_at_unix: u64,
    last_used_at_unix: Option<u64>,
    active: bool,
    trace_enabled: bool,
}

/// Resolves the owning member and token facts for `token`.
///
/// Members only ever resolve their own tokens; admins additionally scan
/// every member's token list. An absent or foreign token is `NotFound`, so
/// a token id never reveals another member's data
/// (`04-usage-views.md` invariant).
fn owner_label(member: &ocp_kernel_accounts::Member, self_id: &UserId) -> String {
    if member.id() == self_id {
        return "you".to_owned();
    }
    let display = member.display_name().trim();
    if display.is_empty() {
        member.id().as_str().to_owned()
    } else {
        display.to_owned()
    }
}

fn token_facts(found: &ocp_kernel_accounts::DownstreamToken) -> TokenFacts {
    TokenFacts {
        name: found.name().as_str().to_owned(),
        masked: tokens::mask_hash_suffix(found.hash()),
        created_at_unix: found.created_at_unix(),
        last_used_at_unix: found.last_used_at_unix(),
        active: found.status() == ocp_kernel_accounts::TokenStatus::Active,
        trace_enabled: found.trace_enabled(),
    }
}

/// Candidate `(owner, label)` pairs the identity may read tokens through:
/// just the member for members, every member for admins.
async fn candidates<S>(
    storage: &S,
    identity: &ConsoleIdentity,
) -> Result<Vec<(UserId, String)>, ConsoleError>
where
    S: AccountStore,
{
    if identity.role() != Role::Admin {
        return Ok(vec![(identity.user_id().clone(), "you".to_owned())]);
    }
    let members = storage
        .list_members()
        .await
        .map_err(|_| ConsoleError::Backend)?;
    Ok(members
        .iter()
        .map(|member| (member.id().clone(), owner_label(member, identity.user_id())))
        .collect())
}

async fn resolve_owner<S>(
    storage: &S,
    identity: &ConsoleIdentity,
    token: &DownstreamKeyId,
) -> Result<(UserId, String, TokenFacts), ConsoleError>
where
    S: AccountStore,
{
    for (user, label) in candidates(storage, identity).await? {
        let owned = storage
            .list_tokens(&user)
            .await
            .map_err(|_| ConsoleError::Backend)?;
        if let Some(found) = owned.iter().find(|existing| existing.id() == token) {
            return Ok((user, label, token_facts(found)));
        }
    }
    Err(ConsoleError::NotFound)
}

fn rollup_tokens(row: &ocp_storage_contract::UsageAggregate) -> u64 {
    row.input_tokens() + row.output_tokens() + row.cache_read_tokens()
}

/// Per-model merged bucket grid: model -> coarse bucket start -> requests.
type ModelBuckets = BTreeMap<String, BTreeMap<u64, f64>>;

/// Queries request counters across every ladder tier finer-or-equal to the
/// span-selected resolution and merges them onto that resolution's grid.
///
/// The rolling ladder of `../core/07-timeseries-metrics.md` *moves* data
/// upward as it ages: a single-tier scan of the span-selected resolution
/// misses everything younger than that tier's compaction horizon (the last
/// ~24h for `1h` queries, the last hour for `30m` queries). Because
/// compaction prunes what it rolls up, every datum lives in exactly one
/// tier at a time, so summing tiers double-counts nothing; because the
/// compaction ratios are integer-aligned, fine buckets always land whole
/// inside coarse buckets.
async fn merged_traffic<S>(
    storage: &S,
    owner: &UserId,
    token: &DownstreamKeyId,
    from_unix_s: u64,
    to_unix_s: u64,
) -> Result<(ModelBuckets, u64), ConsoleError>
where
    S: TimeSeriesStore,
{
    // Shared ladder-union semantics (`ladder_query.rs`): counters regrid
    // exactly onto the span resolution because compaction never duplicates
    // data across tiers and ratios are integer-aligned.
    let streams = crate::ladder_query::union_range_query(
        storage,
        "ocp_requests_total",
        vec![
            LabelMatcher::Eq("user_id".to_owned(), owner.as_str().to_owned()),
            LabelMatcher::Eq("downstream_key_id".to_owned(), token.as_str().to_owned()),
        ],
        from_unix_s,
        to_unix_s,
        &["model"],
        Aggregation::Sum,
    )
    .await?;
    let mut merged: ModelBuckets = BTreeMap::new();
    for stream in &streams {
        let model = stream.labels.get("model").unwrap_or("unknown").to_owned();
        let buckets = merged.entry(model).or_default();
        for point in &stream.points {
            *buckets.entry(point.timestamp_unix_s).or_insert(0.0) += point.value;
        }
    }
    let span = to_unix_s - from_unix_s;
    Ok((
        merged,
        crate::ladder_query::span_resolution(span).duration_secs(),
    ))
}

/// Builds columnar chart series and per-model totals from the merged grid.
fn align_traffic(
    merged: &ModelBuckets,
    bucket_secs: u64,
) -> (TrafficSeries, BTreeMap<String, u64>) {
    let mut model_totals: BTreeMap<String, u64> = BTreeMap::new();
    let mut ts_set = std::collections::BTreeSet::new();
    for (model, buckets) in merged {
        ts_set.extend(buckets.keys().copied());
        for value in buckets.values() {
            *model_totals.entry(model.clone()).or_insert(0) += *value as u64;
        }
    }
    let all_ts: Vec<u64> = ts_set.into_iter().collect();
    let mut ranked: Vec<String> = model_totals.keys().cloned().collect();
    ranked.sort_by_key(|model| {
        (
            std::cmp::Reverse(model_totals.get(model).copied().unwrap_or(0)),
            model.clone(),
        )
    });
    let timestamps: Vec<i64> = all_ts
        .iter()
        .map(|ts| i64::try_from(*ts).unwrap_or(0))
        .collect();
    let series = ranked
        .iter()
        .map(|model| {
            let buckets = merged.get(model);
            all_ts
                .iter()
                .map(|ts| buckets.and_then(|map| map.get(ts).copied()))
                .collect()
        })
        .collect();
    (
        TrafficSeries {
            timestamps,
            labels: ranked,
            series,
            bucket_secs,
        },
        model_totals,
    )
}

fn breakdown_rows(model_totals: &BTreeMap<String, u64>, ranked: &[String]) -> Vec<TokenModelRow> {
    let total: u64 = model_totals.values().sum();
    ranked
        .iter()
        .map(|model| {
            let requests = model_totals.get(model).copied().unwrap_or(0);
            let share = requests
                .saturating_mul(100)
                .checked_div(total)
                .map_or(0, |value| u8::try_from(value.min(100)).unwrap_or(100));
            TokenModelRow {
                model: model.clone(),
                requests,
                share_percent: share,
            }
        })
        .collect()
}

/// Assembles the token usage detail view.
///
/// Every read is scoped first to the resolved owner, so a foreign token id
/// returns `NotFound` before any usage query runs.
pub(crate) async fn assemble<S>(
    storage: &S,
    live_requests: &dyn LiveRequestLog,
    identity: &ConsoleIdentity,
    token: &DownstreamKeyId,
    period: Period,
    model_filter: Option<String>,
    now_unix: u64,
) -> Result<TokenUsageView, ConsoleError>
where
    S: AccountStore + UsageStore + TimeSeriesStore,
{
    let (owner, owner_label, facts) = resolve_owner(storage, identity, token).await?;
    let (from_ms, to_ms) = period.window_ms(now_unix);

    let key_query = UsageQuery::new(
        Some(owner.clone()),
        from_ms,
        to_ms,
        UsageGroup::DownstreamKey,
    )
    .map_err(|_| ConsoleError::Backend)?;
    let key_rows = storage
        .query_usage(&key_query)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let token_rows: Vec<ocp_storage_contract::UsageAggregate> = key_rows
        .iter()
        .filter(|row| row.group() == token.as_str())
        .cloned()
        .collect();
    let totals = headline_totals(&token_rows);
    let owner_tokens: u64 = key_rows.iter().map(rollup_tokens).sum();
    let key_tokens: u64 = token_rows.iter().map(rollup_tokens).sum();
    let share_of_owner_percent = key_tokens
        .saturating_mul(100)
        .checked_div(owner_tokens)
        .map(|pct| u8::try_from(pct.min(100)).unwrap_or(100));

    // Traffic over time: minute-grain dual-written request counters carry
    // both the key and model labels, so the rolling ladder resolution of
    // `../core/07-timeseries-metrics.md` applies; rollups cannot answer this
    // at sub-day grain.
    let from_unix_s = from_ms / 1_000;
    let to_unix_s = to_ms / 1_000;
    let (merged, bucket_secs) =
        merged_traffic(storage, &owner, token, from_unix_s, to_unix_s).await?;
    let (mut traffic, model_totals) = align_traffic(&merged, bucket_secs);

    let mut ranked: Vec<String> = model_totals.keys().cloned().collect();
    ranked.sort_by_key(|model| {
        (
            std::cmp::Reverse(model_totals.get(model).copied().unwrap_or(0)),
            model.clone(),
        )
    });
    let models_available = ranked.clone();

    // The model filter applies to traffic and the breakdown, never the KPI
    // row (`04-usage-views.md` unified anatomy rule 1).
    if let Some(filter) = &model_filter {
        let keep: Vec<usize> = traffic
            .labels
            .iter()
            .enumerate()
            .filter(|(_, label)| *label == filter)
            .map(|(index, _)| index)
            .collect();
        traffic.series = keep
            .iter()
            .map(|index| traffic.series[*index].clone())
            .collect();
        traffic.labels = keep
            .iter()
            .map(|index| traffic.labels[*index].clone())
            .collect();
    }
    let ranked_filtered: Vec<String> = match &model_filter {
        Some(filter) => ranked
            .iter()
            .filter(|model| *model == filter)
            .cloned()
            .collect(),
        None => ranked,
    };
    let breakdown = breakdown_rows(&model_totals, &ranked_filtered);

    let token_names = tokens::token_name_map(storage, &owner).await?;
    let recent: Vec<RequestRow> = live_requests
        .recent_for_user(&owner, crate::dashboard::SCAN_LIMIT)
        .iter()
        .filter(|entry| entry.downstream_key_id == *token)
        .take(8)
        .map(|entry| RequestRow::from_live(entry, None).with_token_lookup(&token_names))
        .collect();

    Ok(TokenUsageView {
        period,
        model_filter,
        token_id: token.as_str().to_owned(),
        token_name: facts.name,
        masked: facts.masked,
        created_at_unix: facts.created_at_unix,
        last_used_at_unix: facts.last_used_at_unix,
        active: facts.active,
        trace_enabled: facts.trace_enabled,
        owner_label,
        totals,
        share_of_owner_percent,
        models_available,
        traffic,
        breakdown,
        recent,
    })
}
