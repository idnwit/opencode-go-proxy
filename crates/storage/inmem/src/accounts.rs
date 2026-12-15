//! `AccountStore` implementation over the in-memory state.

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, TokenHash, TokenStatus, UserId,
};
use ocp_storage_contract::{AccountStore, StorageError};

use crate::{InMemoryStorage, rebuild};

impl AccountStore for InMemoryStorage {
    async fn find_token(
        &self,
        hash: &TokenHash,
    ) -> Result<Option<(Member, DownstreamToken)>, StorageError> {
        let state = self.read()?;
        let Some(id) = state.token_hashes.get(hash) else {
            return Ok(None);
        };
        let Some(token) = state.tokens.get(id) else {
            return Ok(None);
        };
        let Some(member) = state.members.get(token.owner()) else {
            return Ok(None);
        };
        if !member.enabled() {
            return Ok(None);
        }
        Ok(Some((rebuild::member(member)?, rebuild::token(token))))
    }

    async fn find_member(&self, id: &UserId) -> Result<Option<Member>, StorageError> {
        let state = self.read()?;
        state.members.get(id).map(rebuild::member).transpose()
    }

    async fn list_members(&self) -> Result<Vec<Member>, StorageError> {
        let state = self.read()?;
        state.members.values().map(rebuild::member).collect()
    }

    async fn upsert_member(&self, member: &Member) -> Result<(), StorageError> {
        let copy = rebuild::member(member)?;
        self.write()?.members.insert(copy.id().clone(), copy);
        Ok(())
    }

    async fn create_token(&self, token: &DownstreamToken) -> Result<(), StorageError> {
        let mut state = self.write()?;
        if state.tokens.contains_key(token.id()) || state.token_hashes.contains_key(token.hash()) {
            return Err(StorageError::Conflict);
        }
        state.token_hashes.insert(*token.hash(), token.id().clone());
        state
            .tokens
            .insert(token.id().clone(), rebuild::token(token));
        Ok(())
    }

    async fn revoke_token(&self, id: &DownstreamKeyId) -> Result<(), StorageError> {
        let mut state = self.write()?;
        let existing = state.tokens.get(id).ok_or(StorageError::NotFound)?;
        let revoked = DownstreamToken::new(
            existing.id().clone(),
            existing.owner().clone(),
            existing.name().clone(),
            *existing.hash(),
            TokenStatus::Revoked,
            existing.created_at_unix(),
            existing.last_used_at_unix(),
        );
        state.tokens.insert(id.clone(), revoked);
        Ok(())
    }

    async fn list_tokens(&self, owner: &UserId) -> Result<Vec<DownstreamToken>, StorageError> {
        let state = self.read()?;
        Ok(state
            .tokens
            .values()
            .filter(|token| token.owner() == owner)
            .map(rebuild::token)
            .collect())
    }

    async fn touch_token(
        &self,
        id: &DownstreamKeyId,
        used_at_unix: u64,
    ) -> Result<(), StorageError> {
        let mut state = self.write()?;
        let existing = state.tokens.get(id).ok_or(StorageError::NotFound)?;
        let touched = DownstreamToken::new(
            existing.id().clone(),
            existing.owner().clone(),
            existing.name().clone(),
            *existing.hash(),
            existing.status(),
            existing.created_at_unix(),
            Some(used_at_unix),
        );
        state.tokens.insert(id.clone(), touched);
        Ok(())
    }
}
