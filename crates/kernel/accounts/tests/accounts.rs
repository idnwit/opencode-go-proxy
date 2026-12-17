use ocp_kernel_accounts::{
    AccountError, DownstreamKeyId, DownstreamToken, Member, PlaintextToken, Role, Team, TeamId,
    TeamMembership, TokenHash, TokenName, TokenStatus, UserId, hash_token, valid_token_shape,
    verify_token,
};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};

const VALID_TOKEN: &str = "ocp_0123456789abcdefghijklmnopqrstuv";

fn plaintext() -> PlaintextToken {
    PlaintextToken::new(VALID_TOKEN).expect("test token has valid shape")
}

fn member(enabled: bool) -> Member {
    Member::new(
        UserId::new("user-1"),
        "clerk-subject-1".to_string(),
        "member@example.com".to_string(),
        "Member One".to_string(),
        Role::Member,
        enabled,
        None,
    )
    .expect("test member is valid")
}

#[test]
fn valid_token_shape_accepts_spec_shape() {
    assert!(valid_token_shape(VALID_TOKEN));
}

#[test]
fn valid_token_shape_rejects_malformed_values() {
    for case in [
        "",
        "ocp_",
        "0123456789abcdefghijklmnopqrstuv",
        "ocp_0123456789abcdefghijklmnopqrstu",
        "ocp_0123456789abcdefghijklmnopqrstuvw",
        "ocp_0123456789abcdefghijklmnopqrstuV",
        "ocp_0123456789abcdefghij-lmnopqrstuv",
        "OCP_0123456789abcdefghijklmnopqrstuv",
        "ocp_0123456789abcdefghijklmnopqrs uv",
    ] {
        assert!(!valid_token_shape(case), "case={case:?}");
    }
}

#[test]
fn plaintext_token_validates_shape() {
    assert!(PlaintextToken::new(VALID_TOKEN).is_ok());
    assert!(
        matches!(
            PlaintextToken::new("not-a-token"),
            Err(AccountError::InvalidTokenShape)
        ),
        "malformed plaintext must reject"
    );
}

#[test]
fn hash_token_matches_sha256_of_plaintext() {
    // Independent oracle: sha256sum of the plaintext computed outside the crate.
    let expected: [u8; 32] = [
        0x1b, 0x04, 0x9a, 0x8b, 0x82, 0xec, 0x6f, 0x9c, 0x8d, 0x92, 0x6d, 0x80, 0xc4, 0xf9, 0x71,
        0x79, 0xe9, 0x80, 0xea, 0xf5, 0x75, 0x8b, 0x85, 0xa0, 0x44, 0xfe, 0x68, 0xb2, 0x02, 0x4c,
        0xa7, 0x0f,
    ];
    let hash = hash_token(&plaintext());
    assert_eq!(hash.as_bytes(), &expected);
}

#[test]
fn verify_token_matches_and_rejects_in_constant_time_contract() {
    let hash = hash_token(&plaintext());
    assert!(verify_token(&plaintext(), &hash));

    let other = PlaintextToken::new("ocp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").expect("valid shape");
    assert!(!verify_token(&other, &hash));

    let zero = TokenHash::from_bytes([0u8; 32]);
    assert!(!verify_token(&plaintext(), &zero));
}

#[test]
fn constant_time_eq_distinguishes_single_bit_difference() {
    let hash = hash_token(&plaintext());
    let mut flipped = *hash.as_bytes();
    flipped[31] ^= 0x01;
    let tampered = TokenHash::from_bytes(flipped);
    assert!(!hash.constant_time_eq(&tampered));
    assert!(hash.constant_time_eq(&hash));
}

#[test]
fn secrets_are_redacted_in_debug_output() {
    let token = plaintext();
    let debug = format!("{token:?}");
    assert!(!debug.contains(VALID_TOKEN), "debug={debug}");
    assert!(debug.contains("<redacted>"), "debug={debug}");

    let hash = hash_token(&token);
    let debug = format!("{hash:?}");
    assert!(debug.contains("<redacted>"), "debug={debug}");
}

#[test]
fn masked_display_shows_prefix_and_last_four() {
    let masked = plaintext().masked_display();
    assert_eq!(masked, "ocp_…stuv");
    assert!(
        !masked.contains(&VALID_TOKEN[4..8]),
        "masked form must not leak middle characters: {masked}"
    );
}

#[test]
fn token_name_validates_length_in_characters() {
    assert!(TokenName::new("laptop key").is_ok());
    let max = "a".repeat(64);
    assert!(TokenName::new(max).is_ok());
    for (case, value) in [("empty", String::new()), ("too-long", "a".repeat(65))] {
        assert_eq!(
            TokenName::new(value),
            Err(AccountError::InvalidName),
            "case={case}"
        );
    }
}

#[test]
fn member_requires_valid_identity() {
    let base = (
        UserId::new("u"),
        "clerk".to_string(),
        "a@b.co".to_string(),
        "Name".to_string(),
    );
    for (case, clerk, email, display, ok) in [
        ("valid", "clerk", "a@b.co", "Name", true),
        ("empty-clerk", "", "a@b.co", "Name", false),
        ("empty-email", "clerk", "", "Name", false),
        ("email-without-at", "clerk", "nope", "Name", false),
        ("empty-display", "clerk", "a@b.co", "", false),
    ] {
        let result = Member::new(
            base.0.clone(),
            clerk.to_string(),
            email.to_string(),
            display.to_string(),
            Role::Member,
            true,
            None,
        );
        assert_eq!(result.is_ok(), ok, "case={case}");
    }
}

#[test]
fn member_exposes_enabled_flag_role_and_private_policy() {
    let enabled = member(true);
    assert!(enabled.enabled());
    assert_eq!(enabled.role(), Role::Member);
    assert!(enabled.private_policy().is_none());
    assert_eq!(enabled.email(), "member@example.com");
    assert_eq!(enabled.clerk_subject(), "clerk-subject-1");
    assert_eq!(enabled.display_name(), "Member One");
    assert_eq!(enabled.id().as_str(), "user-1");

    let policy = QuotaPolicy::empty();
    let admin = Member::new(
        UserId::new("admin-1"),
        "clerk-admin".to_string(),
        "admin@example.com".to_string(),
        "Admin".to_string(),
        Role::Admin,
        false,
        Some(policy),
    )
    .expect("valid");
    assert_eq!(admin.role(), Role::Admin);
    assert!(!admin.enabled());
    assert!(admin.private_policy().is_some());
}

#[test]
fn downstream_token_metadata_stores_hash_never_plaintext() {
    let hash = hash_token(&plaintext());
    let token = DownstreamToken::new(
        DownstreamKeyId::new("key-1"),
        UserId::new("user-1"),
        TokenName::new("laptop").expect("valid name"),
        hash,
        TokenStatus::Active,
        1_700_000_000,
        None,
    );
    assert_eq!(token.id().as_str(), "key-1");
    assert_eq!(token.owner().as_str(), "user-1");
    assert_eq!(token.name().as_str(), "laptop");
    assert_eq!(token.hash(), &hash);
    assert_eq!(token.status(), TokenStatus::Active);
    assert_eq!(token.created_at_unix(), 1_700_000_000);
    assert_eq!(token.last_used_at_unix(), None);

    let revoked = DownstreamToken::new(
        DownstreamKeyId::new("key-2"),
        UserId::new("user-1"),
        TokenName::new("old").expect("valid name"),
        hash,
        TokenStatus::Revoked,
        1_600_000_000,
        Some(1_650_000_000),
    );
    assert_eq!(revoked.status(), TokenStatus::Revoked);
    assert_eq!(revoked.last_used_at_unix(), Some(1_650_000_000));
}

#[test]
fn team_name_validates_one_to_sixty_four_characters() {
    let mut entries = std::collections::BTreeMap::new();
    entries.insert(Dimension::TokensTotal, QuotaBound::Finite(100));
    let policy = QuotaPolicy::from_dimensions(entries);

    assert!(
        Team::new(
            TeamId::new("t"),
            "core".to_string(),
            QuotaPolicy::empty(),
            0
        )
        .is_ok()
    );
    assert!(Team::new(TeamId::new("t"), "a".repeat(64), QuotaPolicy::empty(), 0).is_ok());
    for (case, name) in [("empty", String::new()), ("too-long", "a".repeat(65))] {
        let result = Team::new(TeamId::new("t"), name, QuotaPolicy::empty(), 0);
        assert!(
            matches!(result, Err(AccountError::InvalidName)),
            "case={case}"
        );
    }

    let team = Team::new(TeamId::new("team-1"), "core".to_string(), policy, 42).expect("valid");
    assert_eq!(team.id().as_str(), "team-1");
    assert_eq!(team.name(), "core");
    assert_eq!(team.created_at_unix(), 42);
    assert_eq!(
        team.policy().get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(100))
    );
}

#[test]
fn team_membership_is_a_bare_join() {
    let membership = TeamMembership::new(TeamId::new("team-1"), UserId::new("user-1"), 7);
    assert_eq!(membership.team_id().as_str(), "team-1");
    assert_eq!(membership.user_id().as_str(), "user-1");
    assert_eq!(membership.created_at_unix(), 7);
}

#[test]
fn error_codes_are_stable() {
    assert_eq!(
        AccountError::InvalidTokenShape.code(),
        "invalid_token_shape"
    );
    assert_eq!(AccountError::InvalidName.code(), "invalid_account_name");
    assert_eq!(
        AccountError::InvalidIdentity.code(),
        "invalid_account_identity"
    );
}

#[test]
fn token_wire_roundtrip_create_hash_verify() {
    // Independent oracle: authentication must accept exactly the created token.
    let created = plaintext();
    let stored = hash_token(&created);
    let presented = PlaintextToken::new(VALID_TOKEN).expect("same wire value re-parsed");
    assert!(verify_token(&presented, &stored));

    let wrong = PlaintextToken::new("ocp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab").expect("valid shape");
    assert!(!verify_token(&wrong, &stored));
}

#[test]
fn trace_enabled_defaults_false_and_updates_via_builder() {
    let m = member(true);
    assert!(!m.trace_enabled());
    let traced_member = m.with_trace_enabled(true);
    assert!(traced_member.trace_enabled());
    assert!(!traced_member.with_trace_enabled(false).trace_enabled());

    let hash = hash_token(&plaintext());
    let token = DownstreamToken::new(
        DownstreamKeyId::new("key-1"),
        UserId::new("user-1"),
        TokenName::new("laptop").expect("valid name"),
        hash,
        TokenStatus::Active,
        1_700_000_000,
        None,
    );
    assert!(!token.trace_enabled());
    let traced_token = token.with_trace_enabled(true);
    assert!(traced_token.trace_enabled());
    assert!(!traced_token.with_trace_enabled(false).trace_enabled());
}
