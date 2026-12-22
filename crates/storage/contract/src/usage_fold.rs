//! Query-time grouping of usage, shared by every storage adapter.

use std::collections::BTreeMap;

use ocp_kernel_metering::{UsageCounters, UsageRecord, utc_day_key};
use ocp_pipeline_core::ProtocolFamily;

use crate::{DEFAULT_PROVIDER, UsageAggregate, UsageGroup};

/// Returns the stored spelling of one protocol family
/// (`docs/specs/core/04-metering.md` schema).
pub fn protocol_key(protocol: ProtocolFamily) -> &'static str {
    match protocol {
        ProtocolFamily::AnthropicMessages => "messages",
        ProtocolFamily::OpenAiResponses => "responses",
        ProtocolFamily::OpenAiChatCompletions => "chat-completions",
    }
}

/// The identity of one stored rollup row. An absent model is empty.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct RollupKeyRef<'a> {
    /// UTC day as `YYYY-MM-DD`.
    pub utc_day: &'a str,
    /// Internal member id.
    pub user_id: &'a str,
    /// Downstream key id.
    pub downstream_key_id: &'a str,
    /// Upstream provider id.
    pub provider: &'a str,
    /// Exact model id.
    pub model: &'a str,
    /// Protocol spelling of [`protocol_key`].
    pub protocol: &'a str,
}

impl RollupKeyRef<'_> {
    fn group_key(&self, group: UsageGroup) -> String {
        match group {
            UsageGroup::User => self.user_id.to_owned(),
            UsageGroup::Model => self.model.to_owned(),
            UsageGroup::Protocol => self.protocol.to_owned(),
            UsageGroup::Day => self.utc_day.to_owned(),
            UsageGroup::DownstreamKey => self.downstream_key_id.to_owned(),
            UsageGroup::DayModel => format!("{}|{}", self.utc_day, self.model),
            UsageGroup::Provider => self.provider.to_owned(),
            UsageGroup::ModelProvider if self.model.is_empty() => format!("—|{}", self.provider),
            UsageGroup::ModelProvider => format!("{}|{}", self.model, self.provider),
        }
    }
}

/// Folds matching records and rollups into one aggregate row per group.
///
/// Adapters only select rows; the grouping and the sums live here, so every
/// backend answers a [`crate::UsageQuery`] identically.
pub struct UsageFold {
    group: UsageGroup,
    groups: BTreeMap<String, (String, UsageCounters)>,
}

impl UsageFold {
    /// Creates an empty fold for one grouping.
    pub fn new(group: UsageGroup) -> Self {
        Self {
            group,
            groups: BTreeMap::new(),
        }
    }

    /// Adds one individual record, attributed to [`DEFAULT_PROVIDER`].
    pub fn add_record(&mut self, record: &UsageRecord) {
        let utc_day = utc_day_key(record.timestamp_unix_ms());
        let key = RollupKeyRef {
            utc_day: &utc_day,
            user_id: record.attribution().user_id().as_str(),
            downstream_key_id: record.attribution().downstream_key_id().as_str(),
            provider: DEFAULT_PROVIDER,
            model: record.model().unwrap_or_default(),
            protocol: protocol_key(record.protocol()),
        };
        self.counters(&key).record(record);
    }

    /// Adds one stored rollup row.
    pub fn add_rollup(&mut self, key: &RollupKeyRef<'_>, counters: &UsageCounters) {
        self.counters(key).merge(counters);
    }

    /// Returns the rows in deterministic group order.
    pub fn finish(self) -> Vec<UsageAggregate> {
        self.groups
            .into_iter()
            .map(|(group, (provider, counters))| {
                UsageAggregate::from_counters(group, provider, counters)
            })
            .collect()
    }

    /// The counters of the group `key` falls into. A group spanning providers
    /// keeps the first one it saw.
    fn counters(&mut self, key: &RollupKeyRef<'_>) -> &mut UsageCounters {
        let (_, counters) = self
            .groups
            .entry(key.group_key(self.group))
            .or_insert_with(|| (key.provider.to_owned(), UsageCounters::default()));
        counters
    }
}
