//! Clerk adapter tests: JWKS verification with generated RSA keys served by
//! a local mock JWKS HTTP server. Keys are test fixtures generated for this
//! suite; they are not real credentials.

use axum::Router;
use axum::routing::get;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use ocp_console_usecases::{SessionToken, SessionVerdict, SessionVerifier};
use serde::Serialize;

use crate::{ClerkClient, ClerkConfig, ClerkSecret, VerifyOutcome, resolve_role};

/// Test-only RSA private key (PKCS8 PEM), generated for this suite.
const TEST_PRIVATE_KEY: &str = r#"-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCZ3Lvp8upEpPPk
ZWlem3jktxaviULbnFii6RM35VBFgxbUS9CZJXScBNhtkPYpxe1W9DPHvY4ZbEwR
/pjRcXiyRn6pzGr5FVY3Vkm3a5uLcNxtnMebGfreKxddxG/x5eiLsbOkow+Ccz5T
/OcRLJ2X0OMsxoFSqoeFi/zQcC+06MrYwC/aU8GZBC11JkAAw+Gn0VwBakOJofVx
wrJbjk6K8T4y+yoEfZD+mM1LuXmylByulkaGNC1u7wLSOL1NMerfZ4SHm1HbZFhf
yh5kCKxa0pLMBjbIWizlaIw0EZ6ZpSxucbDgFvh2cLBin41ekdp7SSH5BrsVkgcm
H7vYYE4rAgMBAAECggEAGAf94aBrLqWE4ltkhb5Kt45RIMGTi7Fztp4ovkY2r2S2
IBpnTkQnXmbzVsmZaRTc6QPjQoM8uoPLrdPSEoRikZWpGuQuoRDQEnyLrvZDqRfL
leMy2erI4AJi9+ZChcme9JKguEovlfRh+8Q4YtpREvExSkEG2d6ApD8lEXk0OlET
u1iRHdaOvE4mo89ueW8Q1tOcaPFv/5rPpnVUYd0fPWsgKhx0QApLPU1pe8UNxErG
4Vf3C4Z2KG73wwFagKv1CMDS+cE0MdyT/imvi4RkffGU1JOHfxNCuhPOmjazV6cO
0ehWor7f86z5x9VjL8p8jtOqktrSTFAlxF36Cr11oQKBgQDKffTkkJJbB/gkTXi7
e9IaVKXcvW2asqncAMV+xbM0n9G+QJ66+tp+7bF6vWSkJW4eXnH+VGgJHiyUWter
l56i5k60iyY+K4a+k9B9L09OUbd6Wv5i1l495nMKsEAd6Hfb6FfQUG4li4+KxwV5
JkIeyFc0SoLBgIcfinnmrzfS9QKBgQDChRpp1wTQCUWVqS013fDSSCeDwOO565th
vOTrxwmXgQXACnR77imkIhgSZsCjTE867whcg+RPKOpxN9OTgmTSAlqlGt1ecIWF
HsP3TzxrFQ8FeuzqY48+/mU7iXzuRqznDvnARX4jyQsG4CZCG8IrT0zt0Zgna/cl
HoFbsgYonwKBgFshuvCPHD854/S6pSaDwHg3NnqVCloAJLAt7LR0V4XMk8HzJTzz
nxhW83RQ/pVdfyTNzrHu3O+Vk+ykwcGpOC0KR8u7gFekkTz+G2vrud5+qnu3rhtf
bQSgzY+26PRM5nyjIbpQKHJfUBfeIFl43XMrKQwQqK5boPSSBvDKVO5tAoGBAJ9S
QbYaxPhX/8R7EmqiY9L4AlVpsZvgHB5LhvyOw45xwPHwHkQ7Z6PlwO2hd3rIz8Qn
cCPGa0Ni8dLVtNeG32kbQH8mp9XoN5Q3BK8VGRlj4C/O5Sl9biBcYTIIhGjtPkTq
ASm4QX6x9fQlt3BCKCEtDIdlOkhfp8ehWrZt85llAoGAVhgiHJlvb+F9FMkC15mS
YGwgZUXQSYRopKX30CpVL+ZxlaQXrMpEAp48C4UeElUyCNEdd6PuKYXC1qXm800H
DGoVPSEeOfpLPZAIUppVoL1IaRkn7d1T3vmO/s9VG/Bh/VgWqE3c/kThFhWOP2si
WBwP6z4RGLa8a5n2MijeEBc=
-----END PRIVATE KEY-----
"#;

/// Base64url RSA modulus matching [`TEST_PRIVATE_KEY`].
const TEST_MODULUS: &str = "mdy76fLqRKTz5GVpXpt45LcWr4lC25xYoukTN-VQRYMW1EvQmSV0nATYbZD2KcXtVvQzx72OGWxMEf6Y0XF4skZ-qcxq-RVWN1ZJt2ubi3DcbZzHmxn63isXXcRv8eXoi7GzpKMPgnM-U_znESydl9DjLMaBUqqHhYv80HAvtOjK2MAv2lPBmQQtdSZAAMPhp9FcAWpDiaH1ccKyW45OivE-MvsqBH2Q_pjNS7l5spQcrpZGhjQtbu8C0ji9TTHq32eEh5tR22RYX8oeZAisWtKSzAY2yFos5WiMNBGemaUsbnGw4Bb4dnCwYp-NXpHae0kh-Qa7FZIHJh-72GBOKw";
/// Base64url RSA exponent (65537).
const TEST_EXPONENT: &str = "AQAB";

fn jwks_json(kid: &str) -> String {
    format!(
        r#"{{"keys":[{{"use":"sig","kty":"RSA","kid":"{kid}","alg":"RS256","n":"{TEST_MODULUS}","e":"{TEST_EXPONENT}"}}]}}"#
    )
}

/// Starts a mock Clerk JWKS server on an ephemeral port; returns its base URL.
async fn mock_jwks_server(kid: &'static str) -> String {
    let json = jwks_json(kid);
    let app = Router::new().route(
        "/.well-known/jwks.json",
        get(move || {
            let body = json.clone();
            async move { body }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test server");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve test server");
    });
    format!("http://{addr}")
}

#[derive(Serialize)]
struct TestClaims {
    sub: String,
    sid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    exp: Option<u64>,
    nbf: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    iss: Option<String>,
    email: Option<String>,
    org_role: Option<String>,
}

fn sign(claims: &TestClaims, kid: &str) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(kid.to_owned());
    jsonwebtoken::encode(
        &header,
        claims,
        &EncodingKey::from_rsa_pem(TEST_PRIVATE_KEY.as_bytes()).expect("test key parses"),
    )
    .expect("test signing works")
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock after epoch")
        .as_secs()
}

fn claims(fapi: &str, exp_offset: i64) -> TestClaims {
    TestClaims {
        sub: "user_2abc".to_owned(),
        sid: "sess_1".to_owned(),
        exp: Some((now() as i64 + exp_offset) as u64),
        nbf: None,
        iss: Some(fapi.to_owned()),
        email: Some("an@example.com".to_owned()),
        org_role: None,
    }
}

fn client(fapi: &str) -> ClerkClient {
    let config = ClerkConfig::new(
        fapi.to_owned(),
        "https://backend.invalid".to_owned(),
        ClerkSecret::new("sk_test_fake".to_owned()),
        vec!["admin@example.com".to_owned()],
    )
    .expect("valid config");
    ClerkClient::new(config)
}

#[tokio::test]
async fn valid_token_verifies_against_mock_jwks() {
    let fapi = mock_jwks_server("kid-1").await;
    let client = client(&fapi);
    let token = sign(&claims(&fapi, 3600), "kid-1");
    let outcome = client
        .verify_detailed(&SessionToken::new(token))
        .await
        .expect("no backend failure");
    let VerifyOutcome::Valid(identity) = outcome else {
        panic!("case=valid token verifies");
    };
    assert_eq!(
        identity.user_id().as_str(),
        "user_2abc",
        "case=sub becomes user id"
    );
    assert_eq!(identity.session_id(), "sess_1", "case=sid carried");
    assert_eq!(
        identity.role(),
        ocp_kernel_accounts::Role::Member,
        "case=member role"
    );
}

#[tokio::test]
async fn expired_token_classifies_as_expired() {
    let fapi = mock_jwks_server("kid-1").await;
    let client = client(&fapi);
    // 120 seconds past expiry, beyond the 30-second leeway.
    let token = sign(&claims(&fapi, -120), "kid-1");
    let outcome = client
        .verify_detailed(&SessionToken::new(token))
        .await
        .expect("no backend failure");
    assert!(
        matches!(outcome, VerifyOutcome::Expired),
        "case=expired within leeway classification"
    );
}

#[tokio::test]
async fn recently_expired_token_passes_within_leeway() {
    let fapi = mock_jwks_server("kid-1").await;
    let client = client(&fapi);
    // 10 seconds past expiry, inside the 30-second leeway of spec rule 2.
    let token = sign(&claims(&fapi, -10), "kid-1");
    let outcome = client
        .verify_detailed(&SessionToken::new(token))
        .await
        .expect("no backend failure");
    assert!(
        matches!(outcome, VerifyOutcome::Valid(_)),
        "case=leeway applies"
    );
}

#[tokio::test]
async fn unknown_kid_fails_closed() {
    let fapi = mock_jwks_server("kid-1").await;
    let client = client(&fapi);
    let token = sign(&claims(&fapi, 3600), "kid-other");
    let outcome = client
        .verify_detailed(&SessionToken::new(token))
        .await
        .expect("no backend failure");
    assert!(
        matches!(outcome, VerifyOutcome::Invalid),
        "case=unknown kid invalid"
    );
}

#[tokio::test]
async fn tampered_token_is_invalid() {
    let fapi = mock_jwks_server("kid-1").await;
    let client = client(&fapi);
    let mut token = sign(&claims(&fapi, 3600), "kid-1");
    token.push('x');
    let outcome = client
        .verify_detailed(&SessionToken::new(token.clone()))
        .await
        .expect("no backend failure");
    assert!(
        matches!(outcome, VerifyOutcome::Invalid),
        "case=tampered signature"
    );
    let garbage = client
        .verify_detailed(&SessionToken::new("not-a-jwt".to_owned()))
        .await
        .expect("no backend failure");
    assert!(
        matches!(garbage, VerifyOutcome::Invalid),
        "case=garbage input"
    );
}

#[tokio::test]
async fn trait_verdict_maps_detailed_outcomes() {
    let fapi = mock_jwks_server("kid-1").await;
    let client = client(&fapi);
    let valid = client
        .verify(&SessionToken::new(sign(&claims(&fapi, 3600), "kid-1")))
        .await
        .expect("verify");
    assert!(
        matches!(valid, SessionVerdict::Valid(_)),
        "case=valid verdict"
    );
    let expired = client
        .verify(&SessionToken::new(sign(&claims(&fapi, -120), "kid-1")))
        .await
        .expect("verify");
    assert!(
        matches!(expired, SessionVerdict::Expired),
        "case=expired verdict"
    );
    let invalid = client
        .verify(&SessionToken::new("junk".to_owned()))
        .await
        .expect("verify");
    assert!(
        matches!(invalid, SessionVerdict::Invalid),
        "case=invalid verdict"
    );
}

#[tokio::test]
async fn bootstrap_admin_email_resolves_admin_regardless_of_org_role() {
    use ocp_kernel_accounts::Role;
    let bootstrap = vec!["admin@example.com".to_owned()];
    let cases = [
        ("admin@example.com", None, Role::Admin, "bootstrap match"),
        ("Admin@Example.com", None, Role::Admin, "case-insensitive"),
        (
            "user@example.com",
            Some("admin"),
            Role::Admin,
            "org admin role",
        ),
        (
            "user@example.com",
            Some("member"),
            Role::Member,
            "org member role",
        ),
        ("user@example.com", None, Role::Member, "no role"),
    ];
    for (email, org, want, case) in cases {
        assert_eq!(resolve_role(email, org, &bootstrap), want, "case={case}");
    }
}

#[tokio::test]
async fn missing_or_wrong_issuer_is_invalid() {
    let fapi = mock_jwks_server("kid-1").await;
    let client = client(&fapi);
    let mut missing = claims(&fapi, 3600);
    missing.iss = None;
    let outcome = client
        .verify_detailed(&SessionToken::new(sign(&missing, "kid-1")))
        .await
        .expect("no backend failure");
    assert!(
        matches!(outcome, VerifyOutcome::Invalid),
        "case=missing iss rejected"
    );
    let mut wrong = claims(&fapi, 3600);
    wrong.iss = Some("https://evil.example.com".to_owned());
    let outcome = client
        .verify_detailed(&SessionToken::new(sign(&wrong, "kid-1")))
        .await
        .expect("no backend failure");
    assert!(
        matches!(outcome, VerifyOutcome::Invalid),
        "case=wrong iss rejected"
    );
}

#[tokio::test]
async fn verified_org_role_claim_survives_into_console_identity() {
    let fapi = mock_jwks_server("kid-1").await;
    let client = client(&fapi);
    let mut with_org = claims(&fapi, 3600);
    with_org.org_role = Some("admin".to_owned());
    let outcome = client
        .verify_detailed(&SessionToken::new(sign(&with_org, "kid-1")))
        .await
        .expect("no backend failure");
    let VerifyOutcome::Valid(identity) = outcome else {
        panic!("case=valid expected");
    };
    assert_eq!(identity.org_role(), Some("admin"), "case=org-role-carried");
    assert_eq!(
        identity.role(),
        ocp_kernel_accounts::Role::Admin,
        "case=org-role-admin"
    );
}

#[tokio::test]
async fn trailing_slash_issuer_normalizes_to_frontend_api() {
    let fapi = mock_jwks_server("kid-1").await;
    let client = client(&fapi);
    let mut slashed = claims(&fapi, 3600);
    slashed.iss = Some(format!("{fapi}/"));
    let outcome = client
        .verify_detailed(&SessionToken::new(sign(&slashed, "kid-1")))
        .await
        .expect("no backend failure");
    assert!(
        matches!(outcome, VerifyOutcome::Valid(_)),
        "case=trailing slash normalized"
    );
}

#[tokio::test]
async fn missing_exp_is_invalid() {
    let fapi = mock_jwks_server("kid-1").await;
    let client = client(&fapi);
    let mut timeless = claims(&fapi, 3600);
    timeless.exp = None;
    let outcome = client
        .verify_detailed(&SessionToken::new(sign(&timeless, "kid-1")))
        .await
        .expect("no backend failure");
    assert!(
        matches!(outcome, VerifyOutcome::Invalid),
        "case=missing exp rejected"
    );
}

#[test]
fn config_refuses_invalid_input() {
    let missing = ClerkConfig::new(
        "https://clerk.example.com".to_owned(),
        "https://api.clerk.example.com".to_owned(),
        ClerkSecret::new("sk".to_owned()),
        vec![],
    );
    assert!(missing.is_err(), "case=no bootstrap admin refused");
    let bad_url = ClerkConfig::new(
        "not-a-url".to_owned(),
        "https://api.clerk.example.com".to_owned(),
        ClerkSecret::new("sk".to_owned()),
        vec!["a@b.c".to_owned()],
    );
    assert!(bad_url.is_err(), "case=invalid url refused");
    let plaintext = ClerkConfig::new(
        "http://clerk.example.com".to_owned(),
        "https://api.clerk.example.com".to_owned(),
        ClerkSecret::new("sk".to_owned()),
        vec!["a@b.c".to_owned()],
    );
    assert!(
        plaintext.is_ok(),
        "case=http accepted; transport is deployer concern"
    );
    let loopback = ClerkConfig::new(
        "http://127.0.0.1:8080".to_owned(),
        "http://localhost:9090".to_owned(),
        ClerkSecret::new("sk".to_owned()),
        vec!["a@b.c".to_owned()],
    );
    assert!(loopback.is_ok(), "case=loopback http allowed");
}

fn sign_raw_jwt<T: Serialize>(header_json: &str, payload: &T) -> String {
    fn b64u(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as usize;
            let b1 = *chunk.get(1).unwrap_or(&0) as usize;
            let b2 = *chunk.get(2).unwrap_or(&0) as usize;
            out.push(TABLE[b0 >> 2] as char);
            out.push(TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
            if chunk.len() > 1 {
                out.push(TABLE[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
            }
            if chunk.len() > 2 {
                out.push(TABLE[b2 & 0x3f] as char);
            }
        }
        out
    }

    let payload_bytes = serde_json::to_vec(payload).expect("serialize payload");
    let signing_input = format!("{}.{}", b64u(header_json.as_bytes()), b64u(&payload_bytes));
    let key = EncodingKey::from_rsa_pem(TEST_PRIVATE_KEY.as_bytes()).expect("test key parses");
    let sig = jsonwebtoken::crypto::sign(signing_input.as_bytes(), &key, Algorithm::RS256)
        .expect("sign test jwt");
    format!("{signing_input}.{sig}")
}

#[tokio::test]
async fn handshake_token_verifies_session_category_and_sanitizes_cookies() {
    #[derive(Serialize)]
    struct HandshakePayload<'a> {
        handshake: Vec<&'a str>,
    }

    let fapi = mock_jwks_server("kid-hs").await;
    let client = client(&fapi);
    let payload = HandshakePayload {
        handshake: vec![
            "__session=tok123; Path=/; HttpOnly",
            "__client_uat=1700000000; Path=/",
            "evil_cookie=nope; Path=/",
            "__session=crlf\r\nInjected: 1",
        ],
    };

    let valid_cat = sign_raw_jwt(
        r#"{"alg":"RS256","cat":"cl_B7d4PD111AAA","kid":"kid-hs","typ":"JWT"}"#,
        &payload,
    );
    let directives = client
        .resolve_handshake(&valid_cat)
        .await
        .expect("valid session category passes");
    assert_eq!(
        directives,
        vec![
            "__session=tok123; Path=/; HttpOnly".to_owned(),
            "__client_uat=1700000000; Path=/".to_owned(),
        ]
    );

    let absent_cat = sign_raw_jwt(r#"{"alg":"RS256","kid":"kid-hs","typ":"JWT"}"#, &payload);
    assert!(
        client.resolve_handshake(&absent_cat).await.is_ok(),
        "case=absent cat tolerated"
    );

    let template_cat = sign_raw_jwt(
        r#"{"alg":"RS256","cat":"cl_B7d4PD222AAA","kid":"kid-hs","typ":"JWT"}"#,
        &payload,
    );
    assert!(
        client.resolve_handshake(&template_cat).await.is_err(),
        "case=jwt template category rejected"
    );
}
