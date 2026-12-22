//! `AccountStore` implementation over the in-memory state.

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, TokenHash, TokenStatus, UserId,
};
use ocp_storage_contract::{AccountStore, StorageError};

use crate::{InMemoryStorage, rebuild, state::State};

fn rebuild_member(
    member: &Member,
    policy: Option<ocp_kernel_quota::QuotaPolicy>,
    trace_enabled: bool,
) -> Result<Member, StorageError> {
    Member::new(
        member.id().clone(),
        member.clerk_subject().to_owned(),
        member.email().to_owned(),
        member.display_name().to_owned(),
        member.role(),
        member.enabled(),
        policy,
    )
    .map(|built| built.with_trace_enabled(trace_enabled))
    .map_err(|_| StorageError::InvalidInput)
}

/// Rebuilds a stored member with its private policy merged from the policy
/// store, the single source of truth (see the storage contract). Members are
/// stored without their policy so the two views can never disagree.
fn member_with_policy(state: &State, member: &Member) -> Result<Member, StorageError> {
    rebuild_member(
        member,
        state.private_policies.get(member.id()).map(rebuild::policy),
        member.trace_enabled(),
    )
}

/// Finds a token by its hash together with its enabled owner.
fn token_with_member(
    state: &State,
    hash: &TokenHash,
) -> Result<Option<(Member, DownstreamToken)>, StorageError> {
    // The hash index prefilters candidates in expected constant time.
    // Index equality on cryptographic digests is not meaningfully
    // timing-sensitive — an attacker cannot iterate on hash prefixes
    // through the random oracle — but the final verification still
    // compares in constant time, as docs/specs/core/03-accounts.md
    // demands of every authentication comparison.
    let Some(id) = state.token_hashes.get(hash) else {
        return Ok(None);
    };
    let Some(token) = state.tokens.get(id) else {
        return Ok(None);
    };
    if !token.hash().constant_time_eq(hash) {
        return Ok(None);
    }
    let Some(member) = state.members.get(token.owner()) else {
        return Ok(None);
    };
    if !member.enabled() {
        return Ok(None);
    }
    Ok(Some((
        member_with_policy(state, member)?,
        rebuild::token(token),
    )))
}

impl AccountStore for InMemoryStorage {
    async fn find_token(
        &self,
        hash: &TokenHash,
    ) -> Result<Option<(Member, DownstreamToken)>, StorageError> {
        self.read(|state| token_with_member(state, hash))
    }

    async fn find_member(&self, id: &UserId) -> Result<Option<Member>, StorageError> {
        self.read(|state| {
            state
                .members
                .get(id)
                .map(|member| member_with_policy(state, member))
                .transpose()
        })
    }

    async fn list_members(&self) -> Result<Vec<Member>, StorageError> {
        self.read(|state| {
            state
                .members
                .values()
                .map(|member| member_with_policy(state, member))
                .collect()
        })
    }

    async fn upsert_member(&self, member: &Member) -> Result<(), StorageError> {
        self.write(|state| {
            // A carried policy syncs into the policy store; absence carries no
            // meaning because provisioning upserts are unconditional, so it
            // never clears an operator-set policy (see the storage contract).
            if let Some(policy) = member.private_policy() {
                state
                    .private_policies
                    .insert(member.id().clone(), rebuild::policy(policy));
            }
            // Members are stored stripped of their policy: the policy store is
            // the single source of truth and read paths merge from it.
            let stripped = rebuild_member(member, None, member.trace_enabled())?;
            state.members.insert(stripped.id().clone(), stripped);
            Ok(())
        })
    }

    async fn create_token(&self, token: &DownstreamToken) -> Result<(), StorageError> {
        self.write(|state| {
            if state.tokens.contains_key(token.id())
                || state.token_hashes.contains_key(token.hash())
            {
                return Err(StorageError::Conflict);
            }
            state.token_hashes.insert(*token.hash(), token.id().clone());
            state
                .tokens
                .insert(token.id().clone(), rebuild::token(token));
            Ok(())
        })
    }

    async fn revoke_token(&self, id: &DownstreamKeyId) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.tokens.get(id).ok_or(StorageError::NotFound)?;
            let revoked = DownstreamToken::new(
                existing.id().clone(),
                existing.owner().clone(),
                existing.name().clone(),
                *existing.hash(),
                TokenStatus::Revoked,
                existing.created_at_unix(),
                existing.last_used_at_unix(),
            )
            .with_trace_enabled(existing.trace_enabled());
            state.tokens.insert(id.clone(), revoked);
            Ok(())
        })
    }

    async fn replace_token(
        &self,
        old_id: &DownstreamKeyId,
        new_token: &DownstreamToken,
    ) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.tokens.get(old_id).ok_or(StorageError::NotFound)?;
            if existing.status() != TokenStatus::Active {
                return Err(StorageError::Conflict);
            }
            if state.tokens.contains_key(new_token.id())
                || state.token_hashes.contains_key(new_token.hash())
            {
                return Err(StorageError::Conflict);
            }
            let revoked = DownstreamToken::new(
                existing.id().clone(),
                existing.owner().clone(),
                existing.name().clone(),
                *existing.hash(),
                TokenStatus::Revoked,
                existing.created_at_unix(),
                existing.last_used_at_unix(),
            )
            .with_trace_enabled(existing.trace_enabled());
            state.tokens.insert(old_id.clone(), revoked);
            state
                .token_hashes
                .insert(*new_token.hash(), new_token.id().clone());
            state
                .tokens
                .insert(new_token.id().clone(), rebuild::token(new_token));
            Ok(())
        })
    }

    async fn list_tokens(&self, owner: &UserId) -> Result<Vec<DownstreamToken>, StorageError> {
        self.read(|state| {
            Ok(state
                .tokens
                .values()
                .filter(|token| token.owner() == owner)
                .map(rebuild::token)
                .collect())
        })
    }

    async fn touch_token(
        &self,
        id: &DownstreamKeyId,
        used_at_unix: u64,
    ) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.tokens.get(id).ok_or(StorageError::NotFound)?;
            let touched = DownstreamToken::new(
                existing.id().clone(),
                existing.owner().clone(),
                existing.name().clone(),
                *existing.hash(),
                existing.status(),
                existing.created_at_unix(),
                Some(used_at_unix),
            )
            .with_trace_enabled(existing.trace_enabled());
            state.tokens.insert(id.clone(), touched);
            Ok(())
        })
    }

    async fn set_member_role(
        &self,
        id: &UserId,
        role: ocp_kernel_accounts::Role,
    ) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.members.get(id).ok_or(StorageError::NotFound)?;
            // Stored members carry no private policy; the policy store is the
            // single source of truth merged back on read.
            let updated = Member::new(
                existing.id().clone(),
                existing.clerk_subject().to_owned(),
                existing.email().to_owned(),
                existing.display_name().to_owned(),
                role,
                existing.enabled(),
                None,
            )
            .map(|member| member.with_trace_enabled(existing.trace_enabled()))
            .map_err(|_| StorageError::InvalidInput)?;
            state.members.insert(id.clone(), updated);
            Ok(())
        })
    }

    async fn set_member_enabled(&self, id: &UserId, enabled: bool) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.members.get(id).ok_or(StorageError::NotFound)?;
            let updated = Member::new(
                existing.id().clone(),
                existing.clerk_subject().to_owned(),
                existing.email().to_owned(),
                existing.display_name().to_owned(),
                existing.role(),
                enabled,
                None,
            )
            .map(|member| member.with_trace_enabled(existing.trace_enabled()))
            .map_err(|_| StorageError::InvalidInput)?;
            state.members.insert(id.clone(), updated);
            Ok(())
        })
    }

    async fn set_member_trace_enabled(
        &self,
        id: &UserId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.members.get(id).ok_or(StorageError::NotFound)?;
            let updated = rebuild_member(existing, None, enabled)?;
            state.members.insert(id.clone(), updated);
            Ok(())
        })
    }

    async fn set_token_trace_enabled(
        &self,
        id: &DownstreamKeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.tokens.get(id).ok_or(StorageError::NotFound)?;
            let updated = rebuild::token(existing).with_trace_enabled(enabled);
            state.tokens.insert(id.clone(), updated);
            Ok(())
        })
    }
}
