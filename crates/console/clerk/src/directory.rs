//! Clerk backend API directory: profile lookup and session revocation.
//!
//! `docs/specs/console/01-identity.md` rule 4: provisioning fetches profile
//! data through the Clerk backend API. Sign-out rule 1: sign-out revokes the
//! session through the backend API using `sid`.

use ocp_console_usecases::{ConsoleError, IdentityDirectory, IdentityProfile};
use serde::Deserialize;

use crate::ClerkClient;

#[derive(Deserialize)]
struct ClerkUser {
    id: String,
    email_addresses: Option<Vec<ClerkEmail>>,
    primary_email_address_id: Option<String>,
    first_name: Option<String>,
    last_name: Option<String>,
    username: Option<String>,
}

#[derive(Deserialize)]
struct ClerkEmail {
    id: String,
    email_address: String,
    verification: Option<ClerkVerification>,
}

#[derive(Deserialize)]
struct ClerkVerification {
    status: Option<String>,
}

impl ClerkEmail {
    fn is_verified(&self) -> bool {
        self.verification
            .as_ref()
            .and_then(|verification| verification.status.as_deref())
            == Some("verified")
    }
}

impl ClerkUser {
    /// Returns the primary address only when Clerk reports it verified:
    /// bootstrap admin grants match this email
    /// (`docs/specs/console/01-identity.md` users-and-roles rules 2 and 10).
    fn verified_primary_email(&self) -> Option<&str> {
        let primary = self.primary_email_address_id.as_deref()?;
        self.email_addresses
            .iter()
            .flatten()
            .find(|entry| entry.id == primary)
            .filter(|entry| entry.is_verified())
            .map(|entry| entry.email_address.as_str())
    }
}

impl IdentityDirectory for ClerkClient {
    async fn profile(&self, subject: &str) -> Result<IdentityProfile, ConsoleError> {
        let url = format!("{}/users/{}", self.config().backend_api(), subject);
        let response = self
            .http
            .get(&url)
            .bearer_auth(self.config().secret().expose())
            .send()
            .await
            .map_err(|_| ConsoleError::Backend)?;
        if !response.status().is_success() {
            return Err(ConsoleError::Backend);
        }
        let user: ClerkUser = response.json().await.map_err(|_| ConsoleError::Backend)?;
        let email = user
            .verified_primary_email()
            .ok_or(ConsoleError::Backend)?
            .to_owned();
        let display = [user.first_name.clone(), user.last_name.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        let display = if display.is_empty() {
            user.username.clone().unwrap_or_else(|| email.clone())
        } else {
            display
        };
        Ok(IdentityProfile::new(user.id, email, display))
    }

    async fn revoke_session(&self, session_id: &str) -> Result<(), ConsoleError> {
        let url = format!(
            "{}/sessions/{}/revoke",
            self.config().backend_api(),
            session_id
        );
        let response = self
            .http
            .post(&url)
            .bearer_auth(self.config().secret().expose())
            .send()
            .await
            .map_err(|_| ConsoleError::Backend)?;
        if response.status().is_success() || response.status().as_u16() == 404 {
            // 404 means the session already expired server-side; revocation is
            // idempotent for sign-out purposes.
            Ok(())
        } else {
            Err(ConsoleError::Backend)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClerkConfig, ClerkSecret};

    async fn profile_from(user_json: &'static str) -> Result<IdentityProfile, ConsoleError> {
        let app = axum::Router::new().route(
            "/users/{id}",
            axum::routing::get(move || std::future::ready(user_json)),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let base = format!("http://{}", listener.local_addr().expect("local addr"));
        tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
        let config = ClerkConfig::new(
            base.clone(),
            base,
            ClerkSecret::new("sk_test_fake".to_owned()),
            vec!["admin@example.com".to_owned()],
        )
        .expect("valid config");
        ClerkClient::new(config).profile("user_1").await
    }

    #[tokio::test]
    async fn verified_primary_email_is_used() {
        let profile = profile_from(
            r#"{"id":"user_1","primary_email_address_id":"e2","email_addresses":[
                {"id":"e1","email_address":"other@example.com","verification":{"status":"verified"}},
                {"id":"e2","email_address":"an@example.com","verification":{"status":"verified"}}]}"#,
        )
        .await
        .expect("profile");
        assert_eq!(profile.email(), "an@example.com");
    }

    #[tokio::test]
    async fn unverified_or_non_primary_email_fails_closed() {
        let cases = [
            (
                "unverified primary",
                r#"{"id":"user_1","primary_email_address_id":"e1","email_addresses":[
                    {"id":"e1","email_address":"admin@example.com","verification":{"status":"unverified"}}]}"#,
            ),
            (
                "verified secondary never replaces an unverified primary",
                r#"{"id":"user_1","primary_email_address_id":"e1","email_addresses":[
                    {"id":"e1","email_address":"admin@example.com","verification":{"status":"expired"}},
                    {"id":"e2","email_address":"an@example.com","verification":{"status":"verified"}}]}"#,
            ),
            (
                "null verification",
                r#"{"id":"user_1","primary_email_address_id":"e1","email_addresses":[
                    {"id":"e1","email_address":"admin@example.com","verification":null}]}"#,
            ),
            (
                "missing verification",
                r#"{"id":"user_1","primary_email_address_id":"e1","email_addresses":[
                    {"id":"e1","email_address":"admin@example.com"}]}"#,
            ),
            (
                "no primary id",
                r#"{"id":"user_1","primary_email_address_id":null,"email_addresses":[
                    {"id":"e1","email_address":"admin@example.com","verification":{"status":"verified"}}]}"#,
            ),
        ];
        for (case, json) in cases {
            assert_eq!(
                profile_from(json).await.err(),
                Some(ConsoleError::Backend),
                "case={case}"
            );
        }
    }
}
