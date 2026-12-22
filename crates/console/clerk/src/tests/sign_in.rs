//! The browser sign-in half of the identity port over real signatures.

use ocp_console_usecases::{BrowserRequest, SessionVerifier};
use serde::Serialize;

use super::{client, mock_jwks_server, sign_raw_jwt};

#[tokio::test]
async fn returning_handshake_completes_sign_in_through_the_port() {
    #[derive(Serialize)]
    struct HandshakePayload<'a> {
        handshake: Vec<&'a str>,
    }

    let fapi = mock_jwks_server("kid-hs").await;
    let client = client(&fapi);
    let token = sign_raw_jwt(
        r#"{"alg":"RS256","kid":"kid-hs","typ":"JWT"}"#,
        &HandshakePayload {
            handshake: vec!["__session=abc; Path=/"],
        },
    );
    let returning = |token: &str| {
        BrowserRequest::new(
            Vec::new(),
            Some(format!("__clerk_handshake={token}")),
            format!("http://localhost:3000/?__clerk_handshake={token}"),
        )
    };
    let done = client
        .complete_sign_in(&returning(&token))
        .await
        .expect("callback present")
        .expect("callback verifies");
    assert_eq!(done.return_to(), Some("http://localhost:3000/"));
    assert_eq!(done.set_cookies(), ["__session=abc; Path=/"]);
    let forged = client.complete_sign_in(&returning("forged")).await;
    assert!(matches!(forged, Some(Err(_))), "case=forged token rejected");
    assert_eq!(
        client.session_cookie_names(),
        ["__session", "__client_uat", "__clerk_db_jwt"],
        "case=sign-out clears every Clerk cookie"
    );
    let plain = BrowserRequest::new(Vec::new(), None, "http://localhost:3000/".to_owned());
    assert!(
        client.complete_sign_in(&plain).await.is_none(),
        "case=no callback"
    );
}
