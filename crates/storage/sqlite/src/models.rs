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
}

#[derive(Model)]
#[table = "private_policies"]
pub(crate) struct PrivatePolicyRow {
    #[key]
    pub(crate) user_id: String,
    pub(crate) policy: String,
}

#[derive(Model)]
#[table = "teams"]
pub(crate) struct TeamRow {
    #[key]
    pub(crate) id: String,
    #[unique]
    pub(crate) name: String,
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
    pub(crate) secret: String,
    pub(crate) enabled: bool,
    pub(crate) free_models_enabled: bool,
    pub(crate) created_at_unix: u64,
    pub(crate) last_enabled_at_unix: u64,
    pub(crate) disable_cause: Option<String>,
}
