//! Lazy member provisioning for verified console identities.

use ocp_kernel_accounts::{Member, Role};
use ocp_storage_contract::AccountStore;

use crate::{ConsoleError, ConsoleIdentity, IdentityDirectory};

/// Provisions the local member for one verified identity when missing and
/// returns the stored member.
///
/// `docs/specs/console/01-identity.md` users-and-roles rules 4, 5, and 10:
///
/// - An existing member never costs a directory call. A verified email claim
///   suffices for a new member too, with the email as display-name fallback;
///   the directory is asked only when the claims do not form a valid member.
/// - Admin comes only from `bootstrap_admin_emails`, matched
///   case-insensitively against the verified email. The role carried by
///   `identity` is never consulted.
/// - A bootstrap-listed member enters enabled as admin and a stored member is
///   upgraded; every other new member starts disabled, and a stored admin is
///   never demoted.
///
/// Concurrent first requests may both upsert: the write is idempotent because
/// both derive the same inputs from verified identity. Callers must reject a
/// returned member that is disabled.
pub async fn provision_member<S, D>(
    storage: &S,
    directory: &D,
    bootstrap_admin_emails: &[String],
    identity: &ConsoleIdentity,
) -> Result<Member, ConsoleError>
where
    S: AccountStore,
    D: IdentityDirectory,
{
    let email = identity.email().unwrap_or("");
    if let Some(member) = find(storage, identity).await? {
        if member.role() == Role::Admin || !bootstrap_listed(bootstrap_admin_emails, email) {
            return Ok(member);
        }
        // A role-only write: rebuilding the row would reset flags such as
        // tracing and could restore stale enablement (rule 5).
        storage
            .set_member_role(member.id(), Role::Admin)
            .await
            .map_err(|_| ConsoleError::Backend)?;
        return stored(storage, identity).await;
    }
    let subject = identity.user_id().as_str();
    let member = match new_member(identity, subject, email, email, bootstrap_admin_emails) {
        Ok(member) => member,
        Err(_) => {
            let profile = directory.profile(subject).await?;
            new_member(
                identity,
                profile.subject(),
                profile.email(),
                profile.display_name(),
                bootstrap_admin_emails,
            )?
        }
    };
    storage
        .upsert_member(&member)
        .await
        .map_err(|_| ConsoleError::Backend)?;
    stored(storage, identity).await
}

fn bootstrap_listed(bootstrap_admin_emails: &[String], email: &str) -> bool {
    bootstrap_admin_emails
        .iter()
        .any(|listed| listed.eq_ignore_ascii_case(email))
}

fn new_member(
    identity: &ConsoleIdentity,
    subject: &str,
    email: &str,
    display_name: &str,
    bootstrap_admin_emails: &[String],
) -> Result<Member, ConsoleError> {
    let admin = bootstrap_listed(bootstrap_admin_emails, email);
    Member::new(
        identity.user_id().clone(),
        subject.to_owned(),
        email.to_owned(),
        display_name.to_owned(),
        if admin { Role::Admin } else { Role::Member },
        admin,
        None,
    )
    .map_err(|_| ConsoleError::InvalidInput)
}

async fn find<S: AccountStore>(
    storage: &S,
    identity: &ConsoleIdentity,
) -> Result<Option<Member>, ConsoleError> {
    storage
        .find_member(identity.user_id())
        .await
        .map_err(|_| ConsoleError::Backend)
}

/// Reads the member back after a write: storage stays the authority for the
/// role and enablement the caller authorizes with.
async fn stored<S: AccountStore>(
    storage: &S,
    identity: &ConsoleIdentity,
) -> Result<Member, ConsoleError> {
    find(storage, identity)
        .await?
        .ok_or(ConsoleError::Unauthenticated)
}
