//! Expected table definitions.

pub(crate) struct ColumnSpec {
    pub(crate) name: &'static str,
    pub(crate) not_null: bool,
}

pub(crate) struct TableSpec {
    pub(crate) name: &'static str,
    pub(crate) columns: &'static [ColumnSpec],
    pub(crate) primary_key: &'static [&'static str],
    pub(crate) unique: &'static [&'static [&'static str]],
}

pub(crate) const fn nn(name: &'static str) -> ColumnSpec {
    ColumnSpec {
        name,
        not_null: true,
    }
}

const fn nullable(name: &'static str) -> ColumnSpec {
    ColumnSpec {
        name,
        not_null: false,
    }
}

const MEMBERS_COLUMNS: [ColumnSpec; 7] = [
    nn("id"),
    nn("clerk_subject"),
    nn("email"),
    nn("display_name"),
    nn("role"),
    nn("enabled"),
    nn("trace_enabled"),
];

const TOKENS_COLUMNS: [ColumnSpec; 8] = [
    nn("id"),
    nn("owner_id"),
    nn("name"),
    nn("hash"),
    nn("status"),
    nn("created_at_unix"),
    nullable("last_used_at_unix"),
    nn("trace_enabled"),
];

const PRIVATE_POLICY_COLUMNS: [ColumnSpec; 2] = [nn("user_id"), nn("policy")];

const TEAMS_COLUMNS: [ColumnSpec; 4] = [nn("id"), nn("name"), nn("policy"), nn("created_at_unix")];

const MEMBERSHIP_COLUMNS: [ColumnSpec; 3] = [nn("team_id"), nn("user_id"), nn("created_at_unix")];

const USAGE_COLUMNS: [ColumnSpec; 19] = [
    nn("id"),
    nn("timestamp_unix_ms"),
    nn("user_id"),
    nn("downstream_key_id"),
    nn("upstream_key_id"),
    nn("session_id"),
    nn("protocol"),
    nullable("model"),
    nullable("input_tokens"),
    nullable("output_tokens"),
    nullable("reasoning_tokens"),
    nullable("cache_read_tokens"),
    nullable("cache_write_tokens"),
    nullable("cost_micro_usd"),
    nullable("billing_source"),
    nullable("allowance"),
    nn("status"),
    nullable("first_byte_ms"),
    nn("total_ms"),
];

const UPSTREAM_KEY_COLUMNS: [ColumnSpec; 10] = [
    nn("id"),
    nn("secret"),
    nn("provider"),
    nullable("config_json"),
    nn("enabled"),
    nn("free_models_enabled"),
    nn("trace_enabled"),
    nn("created_at_unix"),
    nn("last_enabled_at_unix"),
    nullable("disable_cause"),
];

const USAGE_ROLLUPS_COLUMNS: [ColumnSpec; 22] = [
    nn("utc_day"),
    nn("user_id"),
    nn("downstream_key_id"),
    nn("provider"),
    nn("model"),
    nn("protocol"),
    nn("requests"),
    nn("incomplete_requests"),
    nn("failed_requests"),
    nn("input_tokens"),
    nn("output_tokens"),
    nn("reasoning_tokens"),
    nn("cache_read_tokens"),
    nn("cache_write_tokens"),
    nn("cost_micro_usd"),
    nn("allowance"),
    nn("first_byte_ms_sum"),
    nn("first_byte_count"),
    nn("total_ms_sum"),
    nn("gen_ms_sum"),
    nn("gen_output_tokens"),
    nn("cost_known_requests"),
];

const USAGE_ROLLUP_BATCHES_COLUMNS: [ColumnSpec; 2] = [nn("batch_id"), nn("delta_count")];

const TS_SERIES_COLUMNS: [ColumnSpec; 4] = [
    nn("series_id"),
    nn("metric"),
    nn("canonical_key"),
    nn("labels_encoded"),
];

const TS_SAMPLES_COLUMNS: [ColumnSpec; 7] = [
    nn("resolution"),
    nn("bucket_ts"),
    nn("series_id"),
    nn("kind"),
    nn("count"),
    nn("counter_value"),
    nn("payload"),
];

const TS_BATCHES_COLUMNS: [ColumnSpec; 3] =
    [nn("batch_id"), nn("ingested_at_unix_s"), nn("point_count")];

pub(super) fn table_specs() -> Vec<TableSpec> {
    let mut specs = vec![
        TableSpec {
            name: "members",
            columns: &MEMBERS_COLUMNS,
            primary_key: &["id"],
            unique: &[],
        },
        TableSpec {
            name: "tokens",
            columns: &TOKENS_COLUMNS,
            primary_key: &["id"],
            unique: &[&["hash"]],
        },
        TableSpec {
            name: "private_policies",
            columns: &PRIVATE_POLICY_COLUMNS,
            primary_key: &["user_id"],
            unique: &[],
        },
        TableSpec {
            name: "teams",
            columns: &TEAMS_COLUMNS,
            primary_key: &["id"],
            unique: &[&["name"]],
        },
        TableSpec {
            name: "memberships",
            columns: &MEMBERSHIP_COLUMNS,
            primary_key: &["team_id", "user_id"],
            unique: &[],
        },
        TableSpec {
            name: "usage_records",
            columns: &USAGE_COLUMNS,
            primary_key: &["id"],
            unique: &[],
        },
        TableSpec {
            name: "upstream_keys",
            columns: &UPSTREAM_KEY_COLUMNS,
            primary_key: &["id"],
            unique: &[&["secret"]],
        },
        TableSpec {
            name: "usage_rollups",
            columns: &USAGE_ROLLUPS_COLUMNS,
            primary_key: &[
                "utc_day",
                "user_id",
                "downstream_key_id",
                "provider",
                "model",
                "protocol",
            ],
            unique: &[],
        },
        TableSpec {
            name: "usage_rollup_batches",
            columns: &USAGE_ROLLUP_BATCHES_COLUMNS,
            primary_key: &["batch_id"],
            unique: &[],
        },
        TableSpec {
            name: "ts_series",
            columns: &TS_SERIES_COLUMNS,
            primary_key: &["series_id"],
            unique: &[],
        },
        TableSpec {
            name: "ts_samples",
            columns: &TS_SAMPLES_COLUMNS,
            primary_key: &["resolution", "bucket_ts", "series_id"],
            unique: &[],
        },
        TableSpec {
            name: "ts_batches",
            columns: &TS_BATCHES_COLUMNS,
            primary_key: &["batch_id"],
            unique: &[],
        },
    ];
    specs.extend(crate::alias_migrate::alias_table_specs());
    specs.extend(crate::ops_schema::ops_table_specs());
    specs
}
