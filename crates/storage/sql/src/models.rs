#![allow(clippy::too_many_arguments)]

use toasty::Model;

#[derive(Model)]
#[table = "members"]
pub(crate) struct MemberRow {
    #[key]
    pub(crate) id: String,
    pub(crate) clerk_subject: String,
    pub(crate) email: String,
    pub(crate) display_name: String,
    pub(crate) role: String,
    pub(crate) enabled: bool,
    pub(crate) trace_enabled: bool,
}

#[derive(Model)]
#[table = "tokens"]
pub(crate) struct TokenRow {
    #[key]
    pub(crate) id: String,
    #[index]
    pub(crate) owner_id: String,
    pub(crate) name: String,
    #[unique]
    pub(crate) hash: String,
    pub(crate) status: String,
    pub(crate) created_at_unix: u64,
    pub(crate) last_used_at_unix: Option<u64>,
    pub(crate) trace_enabled: bool,
}

#[derive(Model)]
#[table = "private_policies"]
pub(crate) struct PrivatePolicyRow {
    #[key]
    pub(crate) user_id: String,
    #[column(type = text)]
    pub(crate) policy: String,
}

#[derive(Model)]
#[table = "teams"]
pub(crate) struct TeamRow {
    #[key]
    pub(crate) id: String,
    #[unique]
    pub(crate) name: String,
    #[column(type = text)]
    pub(crate) policy: String,
    pub(crate) created_at_unix: u64,
}

#[derive(Model)]
#[table = "memberships"]
#[key(team_id, user_id)]
pub(crate) struct MembershipRow {
    pub(crate) team_id: String,
    pub(crate) user_id: String,
    pub(crate) created_at_unix: u64,
}

#[derive(Model)]
#[table = "usage_records"]
pub(crate) struct UsageRow {
    #[key]
    pub(crate) id: String,
    #[index]
    pub(crate) timestamp_unix_ms: u64,
    #[index]
    pub(crate) user_id: String,
    pub(crate) downstream_key_id: String,
    pub(crate) upstream_key_id: String,
    pub(crate) session_id: String,
    pub(crate) protocol: String,
    pub(crate) model: Option<String>,
    pub(crate) input_tokens: Option<u64>,
    pub(crate) output_tokens: Option<u64>,
    pub(crate) reasoning_tokens: Option<u64>,
    pub(crate) cache_read_tokens: Option<u64>,
    pub(crate) cache_write_tokens: Option<u64>,
    pub(crate) cost_micro_usd: Option<u64>,
    pub(crate) billing_source: Option<String>,
    pub(crate) allowance: Option<u64>,
    pub(crate) status: String,
    pub(crate) first_byte_ms: Option<u64>,
    pub(crate) total_ms: u64,
}

#[derive(Model)]
#[table = "upstream_keys"]
pub(crate) struct UpstreamKeyRow {
    #[key]
    pub(crate) id: String,
    #[unique]
    #[column(type = varchar(255))]
    pub(crate) secret: String,
    #[column(type = varchar(64))]
    pub(crate) provider: String,
    #[column(type = text)]
    pub(crate) config_json: Option<String>,
    pub(crate) enabled: bool,
    pub(crate) free_models_enabled: bool,
    pub(crate) trace_enabled: bool,
    pub(crate) created_at_unix: u64,
    pub(crate) last_enabled_at_unix: u64,
    #[column(type = text)]
    pub(crate) disable_cause: Option<String>,
}

#[derive(Model)]
#[table = "usage_rollups"]
#[key(utc_day, user_id, downstream_key_id, provider, model, protocol)]
pub(crate) struct UsageRollupRow {
    #[column(type = varchar(16))]
    pub(crate) utc_day: String,
    #[index]
    #[column(type = varchar(128))]
    pub(crate) user_id: String,
    #[column(type = varchar(128))]
    pub(crate) downstream_key_id: String,
    #[column(type = varchar(64))]
    pub(crate) provider: String,
    #[column(type = varchar(191))]
    pub(crate) model: String,
    #[column(type = varchar(64))]
    pub(crate) protocol: String,
    pub(crate) requests: u64,
    pub(crate) incomplete_requests: u64,
    pub(crate) failed_requests: u64,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) reasoning_tokens: u64,
    pub(crate) cache_read_tokens: u64,
    pub(crate) cache_write_tokens: u64,
    pub(crate) cost_micro_usd: u64,
    pub(crate) allowance: u64,
    pub(crate) first_byte_ms_sum: u64,
    pub(crate) first_byte_count: u64,
    pub(crate) total_ms_sum: u64,
    pub(crate) gen_ms_sum: u64,
    pub(crate) gen_output_tokens: u64,
    pub(crate) cost_known_requests: u64,
}

#[derive(Model)]
#[table = "usage_rollup_batches"]
pub(crate) struct UsageRollupBatchRow {
    #[key]
    pub(crate) batch_id: String,
    pub(crate) delta_count: u64,
}

#[derive(Model)]
#[table = "ts_series"]
pub(crate) struct TsSeriesRow {
    #[key]
    #[column(type = varchar(64))]
    pub(crate) series_id: String,
    #[index]
    #[column(type = varchar(128))]
    pub(crate) metric: String,
    #[column(type = text)]
    pub(crate) canonical_key: String,
    #[column(type = text)]
    pub(crate) labels_encoded: String,
}

#[derive(Model)]
#[table = "ts_samples"]
#[key(resolution, bucket_ts, series_id)]
pub(crate) struct TsSampleRow {
    #[column(type = varchar(8))]
    pub(crate) resolution: String,
    pub(crate) bucket_ts: u64,
    #[index]
    #[column(type = varchar(64))]
    pub(crate) series_id: String,
    #[column(type = varchar(16))]
    pub(crate) kind: String,
    pub(crate) count: u64,
    pub(crate) counter_value: u64,
    #[column(type = text)]
    pub(crate) payload: String,
}

#[derive(Model)]
#[table = "ts_batches"]
pub(crate) struct TsBatchRow {
    #[key]
    #[column(type = varchar(128))]
    pub(crate) batch_id: String,
    #[index]
    pub(crate) ingested_at_unix_s: u64,
    pub(crate) point_count: u64,
}

#[derive(Model)]
#[table = "ops_checkpoints"]
pub(crate) struct OpsCheckpointRow {
    #[key]
    #[column(type = varchar(191))]
    pub(crate) key_id: String,
    #[column(type = text)]
    pub(crate) boot_id: String,
    #[column(type = text)]
    pub(crate) payload: String,
}

#[derive(Model)]
#[table = "model_aliases"]
pub(crate) struct AliasRow {
    #[key]
    #[column(type = varchar(191))]
    pub(crate) id: String,
    #[column(type = text)]
    pub(crate) targets_json: String,
    pub(crate) created_at_unix: u64,
    pub(crate) updated_at_unix: u64,
    pub(crate) enabled: bool,
}

#[derive(Model)]
#[table = "model_alias_audit"]
pub(crate) struct AliasAuditRow {
    #[key]
    #[column(type = varchar(191))]
    pub(crate) id: String,
    #[index]
    #[column(type = varchar(191))]
    pub(crate) alias_id: String,
    #[column(type = varchar(191))]
    pub(crate) admin_id: String,
    #[column(type = text)]
    pub(crate) old_targets_json: String,
    #[column(type = text)]
    pub(crate) new_targets_json: String,
    pub(crate) at_unix: u64,
}
