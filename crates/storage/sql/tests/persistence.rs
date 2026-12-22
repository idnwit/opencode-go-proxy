//! File-backed persistence tests: fresh schema creation, reopen, and cleanup.
#![cfg(feature = "sqlite")]

mod util;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, PlaintextToken, Role, Team, TeamId, TeamMembership,
    TokenHash, TokenName, TokenStatus, UserId, hash_token,
};
use ocp_kernel_keypool::{DisableReason, KeyId, SessionId};
use ocp_kernel_metering::{Attribution, MicroUsd, UsageRecord, UsageRecordId, UsageStatus};
use ocp_kernel_quota::{Dimension, ModelId, QuotaBound, QuotaPolicy};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{
    AccountStore, KeyPoolStore, QuotaStore, StorageError, StoredUpstreamKey, UpstreamKeySecret,
    UsageGroup, UsageQuery, UsageStore,
};
use ocp_storage_sql::SqlStorage;
use util::secret;

async fn open_path(path: &Path) -> Result<SqlStorage, StorageError> {
    SqlStorage::open(&format!("sqlite:{}", path.display())).await
}

struct TempDb {
    path: PathBuf,
}

fn unique_name(label: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("ocp-storage-sqlite-{}-{label}-{nanos}", std::process::id())
}

impl TempDb {
    fn new(label: &str) -> Self {
        let mut path = std::env::temp_dir();
        path.push(format!("{}.db", unique_name(label)));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        remove_if_exists(&self.path);
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut sidecar = self.path.as_os_str().to_os_string();
            sidecar.push(suffix);
            remove_if_exists(&PathBuf::from(sidecar));
        }
    }
}

fn remove_if_exists(path: &Path) {
    // Best-effort test cleanup; not-found and removal errors are safe to ignore.
    let _ = std::fs::remove_file(path);
}

fn model(value: &str) -> ModelId {
    ModelId::new(value).expect("fixture model id is valid")
}

fn private_policy() -> QuotaPolicy {
    let dimensions = BTreeMap::from([
        (
            Dimension::CostModel(model("model-a")),
            QuotaBound::Finite(250),
        ),
        (
            Dimension::CostModel(model("model-c")),
            QuotaBound::Unlimited,
        ),
        (Dimension::CostTotal, QuotaBound::Finite(1_000_000)),
    ]);
    QuotaPolicy::from_dimensions(dimensions)
}

fn team_policy() -> QuotaPolicy {
    let dimensions = BTreeMap::from([
        (Dimension::CostTotal, QuotaBound::Finite(500)),
        (
            Dimension::CostModel(model("model-b")),
            QuotaBound::Unlimited,
        ),
    ]);
    QuotaPolicy::from_dimensions(dimensions)
}

fn policy_entries(policy: &QuotaPolicy) -> Vec<(Dimension, QuotaBound)> {
    policy
        .iter()
        .map(|(dimension, bound)| (dimension.clone(), *bound))
        .collect()
}

fn persisted_member() -> Member {
    Member::new(
        UserId::new("alice"),
        "clerk_alice".to_owned(),
        "alice@example.com".to_owned(),
        "Alice Persisted".to_owned(),
        Role::Admin,
        true,
        Some(private_policy()),
    )
    .expect("valid member")
}

fn persisted_token() -> (DownstreamToken, TokenHash) {
    let plaintext = PlaintextToken::new(secret('a')).expect("shape valid");
    let hash = hash_token(&plaintext);
    let token = DownstreamToken::new(
        DownstreamKeyId::new("tok-1"),
        UserId::new("alice"),
        TokenName::new("laptop").expect("valid token name"),
        hash,
        TokenStatus::Active,
        2_000,
        Some(3_000),
    );
    (token, hash)
}

fn persisted_team() -> Team {
    Team::new(
        TeamId::new("red"),
        "Red Team".to_owned(),
        team_policy(),
        4_000,
    )
    .expect("valid team")
}

fn persisted_membership() -> TeamMembership {
    TeamMembership::new(TeamId::new("red"), UserId::new("alice"), 5_000)
}

fn persisted_usage() -> UsageRecord {
    UsageRecord::from_parts(
        UsageRecordId::new("usage-1"),
        6_000,
        Attribution::new(
            UserId::new("alice"),
            DownstreamKeyId::new("tok-1"),
            KeyId::new("primary"),
            SessionId::new("session-1"),
        ),
        ProtocolFamily::OpenAiResponses,
        Some("model-persist".to_owned()),
        Some(11),
        Some(22),
        Some(33),
        Some(44),
        Some(55),
        Some(MicroUsd::new(66_000_001)),
        Some("persist-billing".to_owned()),
        Some(77),
        UsageStatus::Incomplete,
        Some(88),
        99,
    )
}

fn key(id: &str, secret_value: &str, enabled: bool, created_at: u64) -> StoredUpstreamKey {
    StoredUpstreamKey::new(
        KeyId::new(id),
        UpstreamKeySecret::new(secret_value.to_owned()),
        enabled,
        created_at,
    )
}

fn assert_member_matches(member: &Member) {
    assert_eq!(member.id().as_str(), "alice");
    assert_eq!(member.clerk_subject(), "clerk_alice");
    assert_eq!(member.email(), "alice@example.com");
    assert_eq!(member.display_name(), "Alice Persisted");
    assert_eq!(member.role(), Role::Admin);
    assert!(member.enabled());
    assert_eq!(
        policy_entries(member.private_policy().expect("member policy")),
        policy_entries(&private_policy())
    );
}

fn assert_token_matches(token: &DownstreamToken, hash: &TokenHash) {
    assert_eq!(token.id().as_str(), "tok-1");
    assert_eq!(token.owner().as_str(), "alice");
    assert_eq!(token.name().as_str(), "laptop");
    assert!(token.hash().constant_time_eq(hash));
    assert_eq!(token.status(), TokenStatus::Active);
    assert_eq!(token.created_at_unix(), 2_000);
    assert_eq!(token.last_used_at_unix(), Some(3_000));
}

fn assert_team_matches(team: &Team) {
    assert_eq!(team.id().as_str(), "red");
    assert_eq!(team.name(), "Red Team");
    assert_eq!(team.created_at_unix(), 4_000);
    assert_eq!(
        policy_entries(team.policy()),
        policy_entries(&team_policy())
    );
}

fn assert_usage_matches(got: &UsageRecord) {
    let expected = persisted_usage();
    assert_eq!(got.id().as_str(), expected.id().as_str());
    assert_eq!(got.timestamp_unix_ms(), expected.timestamp_unix_ms());
    assert_eq!(got.protocol(), expected.protocol());
    assert_eq!(got.model(), expected.model());
    assert_eq!(got.input_tokens(), expected.input_tokens());
    assert_eq!(got.output_tokens(), expected.output_tokens());
    assert_eq!(got.reasoning_tokens(), expected.reasoning_tokens());
    assert_eq!(got.cache_read_tokens(), expected.cache_read_tokens());
    assert_eq!(got.cache_write_tokens(), expected.cache_write_tokens());
    assert_eq!(
        got.cost().map(|cost| cost.value()),
        expected.cost().map(|cost| cost.value())
    );
    assert_eq!(got.billing_source(), expected.billing_source());
    assert_eq!(got.allowance(), expected.allowance());
    assert_eq!(got.status(), expected.status());
    assert_eq!(got.first_byte_ms(), expected.first_byte_ms());
    assert_eq!(got.total_ms(), expected.total_ms());
    assert_eq!(
        got.attribution().user_id().as_str(),
        expected.attribution().user_id().as_str()
    );
    assert_eq!(
        got.attribution().downstream_key_id().as_str(),
        expected.attribution().downstream_key_id().as_str()
    );
    assert_eq!(
        got.attribution().upstream_key_id().as_str(),
        expected.attribution().upstream_key_id().as_str()
    );
    assert_eq!(
        got.attribution().session_id().as_str(),
        expected.attribution().session_id().as_str()
    );
}

#[tokio::test]
async fn reopen_preserves_all_data_and_enablement() {
    let temp = TempDb::new("reopen");
    let user = UserId::new("alice");
    let member_fixture = persisted_member();
    let (token_fixture, hash) = persisted_token();
    let storage = open_path(temp.path())
        .await
        .expect("fresh file opens and creates schema");
    storage
        .upsert_member(&member_fixture)
        .await
        .expect("seed member");
    storage
        .create_token(&token_fixture)
        .await
        .expect("seed token");
    storage
        .upsert_team(&persisted_team())
        .await
        .expect("seed team");
    storage
        .upsert_membership(&persisted_membership())
        .await
        .expect("seed membership");
    storage
        .append_usage(persisted_usage())
        .await
        .expect("seed usage");
    storage
        .upsert_upstream_key(&key("primary", "upstream-primary", true, 7_000))
        .await
        .expect("seed primary key");
    storage
        .set_upstream_key_enabled(&KeyId::new("primary"), false, 8_000)
        .await
        .expect("disable primary key");
    storage
        .upsert_upstream_key(&key("secondary", "upstream-secondary", false, 9_000))
        .await
        .expect("seed secondary key");
    storage
        .set_upstream_key_enabled(&KeyId::new("secondary"), true, 9_500)
        .await
        .expect("enable secondary key");
    storage
        .upsert_upstream_key(&key("latched", "upstream-latched", true, 10_000))
        .await
        .expect("seed latched key");
    storage
        .latch_invalid_credential(&KeyId::new("latched"), 10_001)
        .await
        .expect("latch invalid credential");
    drop(storage);

    let storage = open_path(temp.path())
        .await
        .expect("existing schema reopens without failing");
    let member = storage
        .find_member(&user)
        .await
        .expect("read member")
        .expect("member persisted");
    assert_member_matches(&member);
    let members = storage.list_members().await.expect("list members");
    assert_eq!(members.len(), 1);
    assert_member_matches(&members[0]);
    assert_eq!(
        policy_entries(
            &storage
                .private_policy(&user)
                .await
                .expect("read private policy")
                .expect("policy persisted")
        ),
        policy_entries(&private_policy())
    );
    let (owner, token) = storage
        .find_token(&hash)
        .await
        .expect("find token")
        .expect("token persisted");
    assert_member_matches(&owner);
    assert_token_matches(&token, &hash);
    let tokens = storage.list_tokens(&user).await.expect("list tokens");
    assert_eq!(tokens.len(), 1);
    assert_token_matches(&tokens[0], &hash);

    let team = storage
        .find_team(&TeamId::new("red"))
        .await
        .expect("find team")
        .expect("team persisted");
    assert_team_matches(&team);
    let teams = storage.list_teams().await.expect("list teams");
    assert_eq!(teams.len(), 1);
    assert_team_matches(&teams[0]);
    let member_memberships = storage
        .memberships_for_member(&user)
        .await
        .expect("member memberships");
    assert_eq!(member_memberships.len(), 1);
    assert_eq!(member_memberships[0].team_id().as_str(), "red");
    assert_eq!(member_memberships[0].user_id().as_str(), "alice");
    assert_eq!(member_memberships[0].created_at_unix(), 5_000);
    let team_memberships = storage
        .memberships_for_team(&TeamId::new("red"))
        .await
        .expect("team memberships");
    assert_eq!(team_memberships.len(), 1);
    let team_policies = storage
        .team_policies_for_member(&user)
        .await
        .expect("team policies");
    assert_eq!(team_policies.len(), 1);
    assert_eq!(
        policy_entries(&team_policies[0]),
        policy_entries(&team_policy())
    );

    let records = storage.member_usage(&user, 10).await.expect("member usage");
    assert_eq!(records.len(), 1);
    assert_usage_matches(&records[0]);
    let aggregate = storage
        .query_usage(
            &UsageQuery::new(Some(user.clone()), 0, 10_000, UsageGroup::User).expect("valid query"),
        )
        .await
        .expect("query usage");
    assert_eq!(aggregate.len(), 1);
    assert_eq!(aggregate[0].group(), "alice");
    assert_eq!(aggregate[0].requests(), 1);
    assert_eq!(aggregate[0].input_tokens(), 11);
    assert_eq!(aggregate[0].output_tokens(), 22);
    assert_eq!(aggregate[0].cache_read_tokens(), 44);
    assert_eq!(aggregate[0].cost_micro_usd(), 66_000_001);
    assert_eq!(aggregate[0].allowance(), 77);

    let keys = storage.list_upstream_keys().await.expect("list keys");
    let ids: Vec<&str> = keys.iter().map(|stored| stored.id().as_str()).collect();
    assert_eq!(ids, vec!["latched", "primary", "secondary"]);
    assert_eq!(keys[0].secret().expose(), "upstream-latched");
    assert!(!keys[0].enabled(), "case=latched-disabled-persists");
    assert_eq!(
        keys[0].disable_cause(),
        Some(DisableReason::InvalidCredential),
        "case=latched-cause-persists"
    );
    assert_eq!(keys[0].last_enabled_at_unix(), 10_000);
    assert_eq!(keys[1].secret().expose(), "upstream-primary");
    assert_eq!(keys[1].created_at_unix(), 7_000);
    assert!(!keys[1].enabled());
    assert_eq!(
        keys[1].disable_cause(),
        Some(DisableReason::Manual),
        "case=manual-cause-persists"
    );
    assert_eq!(keys[1].last_enabled_at_unix(), 7_000);
    assert_eq!(keys[2].secret().expose(), "upstream-secondary");
    assert_eq!(keys[2].created_at_unix(), 9_000);
    assert!(keys[2].enabled());
    assert_eq!(keys[2].disable_cause(), None, "case=enabled-has-no-cause");
    assert_eq!(keys[2].last_enabled_at_unix(), 9_500);

    let duplicate = key("other", "upstream-primary", true, 10_000);
    let error = storage
        .upsert_upstream_key(&duplicate)
        .await
        .expect_err("duplicate secret still conflicts after reopen");
    assert_eq!(error, StorageError::Conflict);
}

#[tokio::test]
async fn invalid_database_file_maps_to_unavailable() {
    let temp = TempDb::new("invalid");
    std::fs::write(temp.path(), b"not a sqlite database").expect("write invalid file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o600))
            .expect("private invalid file");
    }
    let result = open_path(temp.path()).await;
    assert!(
        matches!(result, Err(StorageError::Unavailable)),
        "case=invalid_database_file"
    );
}

#[tokio::test]
async fn fresh_file_starts_empty() {
    let temp = TempDb::new("empty");
    let storage = open_path(temp.path()).await.expect("fresh open");
    assert!(
        storage
            .list_members()
            .await
            .expect("list members")
            .is_empty()
    );
    assert!(
        storage
            .list_tokens(&UserId::new("alice"))
            .await
            .expect("list tokens")
            .is_empty()
    );
    assert!(storage.list_teams().await.expect("list teams").is_empty());
    assert!(
        storage
            .list_upstream_keys()
            .await
            .expect("list keys")
            .is_empty()
    );
    assert!(
        storage
            .member_usage(&UserId::new("alice"), 10)
            .await
            .expect("usage")
            .is_empty()
    );
    assert!(
        storage
            .private_policy(&UserId::new("alice"))
            .await
            .expect("policy")
            .is_none()
    );
}

#[tokio::test]
async fn missing_parent_directory_maps_to_unavailable() {
    let mut path = std::env::temp_dir();
    path.push(unique_name("missing"));
    path.push("db.sqlite");
    let result = open_path(&path).await;
    assert!(
        matches!(result, Err(StorageError::Unavailable)),
        "case=missing_parent_directory"
    );
}

#[tokio::test]
async fn downstream_token_plaintext_never_appears_in_database_file() {
    let temp = TempDb::new("plaintext");
    let user = UserId::new("alice");
    let plaintext_secret = secret('q');
    let plaintext = PlaintextToken::new(plaintext_secret.clone()).expect("shape valid");
    let hash = hash_token(&plaintext);
    let token_fixture = DownstreamToken::new(
        DownstreamKeyId::new("tok-1"),
        user.clone(),
        TokenName::new("laptop").expect("valid name"),
        hash,
        TokenStatus::Active,
        2_000,
        None,
    );
    let storage = open_path(temp.path()).await.expect("fresh file opens");
    storage
        .upsert_member(&persisted_member())
        .await
        .expect("seed member");
    storage
        .create_token(&token_fixture)
        .await
        .expect("seed token");
    drop(storage);

    let mut bytes = std::fs::read(temp.path()).expect("read database file");
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = temp.path().as_os_str().to_os_string();
        sidecar.push(suffix);
        if let Ok(extra) = std::fs::read(PathBuf::from(sidecar)) {
            bytes.extend_from_slice(&extra);
        }
    }
    assert!(!bytes.is_empty(), "case=file-has-bytes");
    let needle = plaintext_secret.as_bytes();
    assert!(
        !bytes.windows(needle.len()).any(|window| window == needle),
        "case=plaintext-absent"
    );
    // The token row is present: only its lowercase hex digest is stored.
    let hex_hash: String = hash
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(
        bytes
            .windows(hex_hash.len())
            .any(|window| window == hex_hash.as_bytes()),
        "case=hash-present"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn fresh_database_file_is_private_on_unix() {
    use std::os::unix::fs::PermissionsExt;

    let temp = TempDb::new("perms");
    let storage = open_path(temp.path()).await.expect("fresh file opens");
    drop(storage);
    let metadata = std::fs::metadata(temp.path()).expect("metadata");
    let mode = metadata.permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "case=fresh-file-mode-0600");
}

#[cfg(unix)]
#[tokio::test]
async fn existing_file_with_group_or_other_permissions_fails_closed_on_unix() {
    use std::os::unix::fs::PermissionsExt;

    for mode in [0o644, 0o640, 0o604] {
        let temp = TempDb::new(&format!("perm-empty-{mode:o}"));
        std::fs::write(temp.path(), b"").expect("create empty file");
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(mode))
            .expect("chmod");
        let result = open_path(temp.path()).await;
        assert!(
            matches!(result, Err(StorageError::Unavailable)),
            "case=empty-file-mode-{mode:o}"
        );
    }

    let temp = TempDb::new("perm-nonempty");
    let storage = open_path(temp.path()).await.expect("fresh file opens");
    drop(storage);
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o644))
        .expect("chmod broad");
    let result = open_path(temp.path()).await;
    assert!(
        matches!(result, Err(StorageError::Unavailable)),
        "case=nonempty-file-mode-0644"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn existing_private_empty_file_is_accepted_on_unix() {
    use std::os::unix::fs::PermissionsExt;

    let temp = TempDb::new("perm-private-empty");
    std::fs::write(temp.path(), b"").expect("create empty file");
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o600))
        .expect("chmod private");
    let storage = open_path(temp.path())
        .await
        .expect("private empty file accepted");
    assert!(
        storage
            .list_upstream_keys()
            .await
            .expect("list keys")
            .is_empty(),
        "case=private-empty-initialized"
    );
}
