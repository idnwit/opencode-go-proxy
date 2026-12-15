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
            .email_addresses
            .as_ref()
            .and_then(|emails| {
                let primary = user.primary_email_address_id.as_deref();
                emails
                    .iter()
                    .find(|entry| Some(entry.id.as_str()) == primary)
                    .or_else(|| emails.first())
            })
            .map(|entry| entry.email_address.clone())
            .ok_or(ConsoleError::Backend)?;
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
