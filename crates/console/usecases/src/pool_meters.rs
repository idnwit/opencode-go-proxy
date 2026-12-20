//! Meter polling and the latest-successful-poll cache for the pool console
//! (`docs/specs/console/06-key-pool.md` rules 4-5).

use parking_lot::RwLock;
use std::collections::HashMap;

use ocp_kernel_keypool::{KeyId, MeterSnapshot, MeterStatus, UnixSeconds, UpstreamMeters};
use ocp_upstream_contract::{UpstreamClient, UpstreamCredential, UpstreamMeter, UpstreamUsage};

use super::pool::{METER_CACHE_TTL_SECS, METER_FETCH_CONCURRENCY};

pub(crate) struct CachedUsage {
    fetched_at: UnixSeconds,
    meters: UpstreamMeters,
}

/// Latest-successful-poll meter cache owned by the console use cases.
///
/// The TTL bounds refetch frequency only: a failed poll keeps the previous
/// successful entry, because rule 4 makes meters "the latest successful
/// upstream poll" — never a fabricated zero.
#[derive(Default)]
pub(crate) struct MeterCache {
    entries: RwLock<HashMap<KeyId, CachedUsage>>,
}

impl MeterCache {
    /// Creates an empty cache.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn fresh(&self, key: &KeyId, now: UnixSeconds) -> bool {
        let entries = self.entries.read();
        entries
            .get(key)
            .is_some_and(|entry| now.saturating_sub(entry.fetched_at) < METER_CACHE_TTL_SECS)
    }

    pub(crate) fn get(&self, key: &KeyId) -> Option<UpstreamMeters> {
        self.entries
            .read()
            .get(key)
            .map(|entry| entry.meters.clone())
    }

    pub(crate) fn insert(&self, key: KeyId, meters: UpstreamMeters, now: UnixSeconds) {
        let mut entries = self.entries.write();
        entries.insert(
            key,
            CachedUsage {
                fetched_at: now,
                meters,
            },
        );
    }
}

/// Converts contract meters into kernel snapshots observed at `now`.
pub(crate) fn to_kernel_meters(usage: &UpstreamUsage, now: UnixSeconds) -> UpstreamMeters {
    fn convert(meter: Option<&UpstreamMeter>, now: UnixSeconds) -> Option<MeterSnapshot> {
        meter.map(|meter| {
            MeterSnapshot::new(
                if meter.rate_limited() {
                    MeterStatus::RateLimited
                } else {
                    MeterStatus::Ok
                },
                meter.percent(),
                meter.resets_at_unix(),
                now,
            )
        })
    }
    UpstreamMeters::new(
        convert(usage.rolling(), now),
        convert(usage.weekly(), now),
        convert(usage.monthly(), now),
    )
    .with_availability(usage.availability().map(|snapshot| {
        ocp_kernel_keypool::AvailabilitySnapshot {
            available: snapshot.available,
            balances: snapshot.balances.clone(),
            observed_at_unix: now,
        }
    }))
}

/// Polls `/v1/usage` for the given `(key id, secret material)` pairs with
/// bounded concurrency; failures yield no entry for that key.
///
/// The upstream adapter enforces its own meter-endpoint timeout
/// (`METER_ENDPOINT_TIMEOUT` in the opencode-go client), so one hung provider
/// cannot block the page forever.
pub(crate) async fn poll_meters<U>(
    upstream: &U,
    keys: &[(KeyId, String)],
    now: UnixSeconds,
) -> Vec<(KeyId, UpstreamMeters)>
where
    U: UpstreamClient,
{
    let mut out = Vec::new();
    for chunk in keys.chunks(METER_FETCH_CONCURRENCY) {
        let futures: Vec<_> = chunk
            .iter()
            .map(|(id, secret)| {
                let credential = UpstreamCredential::new(secret.clone());
                let id = id.clone();
                async move { (id, upstream.usage(&credential).await) }
            })
            .collect();
        for (id, result) in futures_util::future::join_all(futures).await {
            if let Ok(usage) = result {
                out.push((id, to_kernel_meters(&usage, now)));
            }
        }
    }
    out
}
