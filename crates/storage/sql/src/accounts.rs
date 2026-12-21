use std::collections::BTreeMap;

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, TokenHash, TokenName, TokenStatus, UserId,
};
use ocp_storage_contract::{AccountStore, StorageError};

use crate::{
    SqlStorage, codec,
    error::map_error,
    models::{MemberRow, PrivatePolicyRow, TokenRow},
    storage::begin_tx,
};

fn member_from_row(row: MemberRow, policy: Option<&str>) -> Result<Member, StorageError> {
    let role = codec::decode_role(&row.role)?;
    let policy = policy.map(codec::decode_policy).transpose()?;
    Member::new(
        UserId::new(row.id),
        row.clerk_subject,
        row.email,
        row.display_name,
        role,
        row.enabled,
        policy,
    )
    .map(|member| member.with_trace_enabled(row.trace_enabled))
    .map_err(|_| StorageError::Unavailable)
}

fn token_from_row(row: TokenRow) -> Result<DownstreamToken, StorageError> {
    let hash = codec::decode_hash(&row.hash)?;
    let status = codec::decode_token_status(&row.status)?;
    let name = TokenName::new(row.name).map_err(|_| StorageError::Unavailable)?;
    Ok(DownstreamToken::new(
        DownstreamKeyId::new(row.id),
        UserId::new(row.owner_id),
        name,
        hash,
        status,
        row.created_at_unix,
        row.last_used_at_unix,
    )
    .with_trace_enabled(row.trace_enabled))
}

impl AccountStore for SqlStorage {
    async fn find_token(
        &self,
        hash: &TokenHash,
    ) -> Result<Option<(Member, DownstreamToken)>, StorageError> {
        let encoded = codec::encode_hash(hash);
        let mut db = self.db();
        let token = TokenRow::filter_by_hash(encoded)
            .first()
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        let Some(token) = token else {
            return Ok(None);
        };
        let stored_hash = codec::decode_hash(&token.hash)?;
        if !stored_hash.constant_time_eq(hash) {
            return Ok(None);
        }
        let owner = MemberRow::filter_by_id(token.owner_id.as_str())
            .first()
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        let Some(owner) = owner else {
            return Ok(None);
        };
        if !owner.enabled {
            return Ok(None);
        }
        let policy = PrivatePolicyRow::filter_by_user_id(owner.id.as_str())
            .first()
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        Ok(Some((
            member_from_row(owner, policy.as_ref().map(|row| row.policy.as_str()))?,
            token_from_row(token)?,
        )))
    }

    async fn find_member(&self, id: &UserId) -> Result<Option<Member>, StorageError> {
        let mut db = self.db();
        let row = MemberRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let policy = PrivatePolicyRow::filter_by_user_id(id.as_str())
            .first()
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        Ok(Some(member_from_row(
            row,
            policy.as_ref().map(|row| row.policy.as_str()),
        )?))
    }

    async fn list_members(&self) -> Result<Vec<Member>, StorageError> {
        let mut db = self.db();
        let mut rows = MemberRow::all().exec(&mut db).await.map_err(map_error)?;
        rows.sort_by(|left, right| left.id.cmp(&right.id));
        let policy_rows = PrivatePolicyRow::all()
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        let policies: BTreeMap<String, String> = policy_rows
            .into_iter()
            .map(|row| (row.user_id, row.policy))
            .collect();
        rows.into_iter()
            .map(|row| {
                let policy = policies.get(&row.id).map(String::as_str);
                member_from_row(row, policy)
            })
            .collect()
    }

    async fn upsert_member(&self, member: &Member) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        if let Some(policy) = member.private_policy() {
            crate::quota::upsert_policy_row(
                &mut tx,
                member.id().as_str(),
                codec::encode_policy(policy),
            )
            .await?;
        }
        let existing = MemberRow::filter_by_id(member.id().as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let role = codec::encode_role(member.role());
        match existing {
            Some(mut row) => {
                row.update()
                    .clerk_subject(member.clerk_subject())
                    .email(member.email())
                    .display_name(member.display_name())
                    .role(role)
                    .enabled(member.enabled())
                    .trace_enabled(member.trace_enabled())
                    .exec(&mut tx)
                    .await
                    .map_err(map_error)?;
            }
            None => {
                MemberRow::create()
                    .id(member.id().as_str())
                    .clerk_subject(member.clerk_subject())
                    .email(member.email())
                    .display_name(member.display_name())
                    .role(role)
                    .enabled(member.enabled())
                    .trace_enabled(member.trace_enabled())
                    .exec(&mut tx)
                    .await
                    .map_err(map_error)?;
            }
        }
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn create_token(&self, token: &DownstreamToken) -> Result<(), StorageError> {
        let mut db = self.db();
        TokenRow::create()
            .id(token.id().as_str())
            .owner_id(token.owner().as_str())
            .name(token.name().as_str())
            .hash(codec::encode_hash(token.hash()))
            .status(codec::encode_token_status(token.status()))
            .created_at_unix(token.created_at_unix())
            .last_used_at_unix(token.last_used_at_unix())
            .trace_enabled(token.trace_enabled())
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        Ok(())
    }

    async fn revoke_token(&self, id: &DownstreamKeyId) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = TokenRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        row.update()
            .status(codec::encode_token_status(TokenStatus::Revoked))
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn replace_token(
        &self,
        old_id: &DownstreamKeyId,
        new_token: &DownstreamToken,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = TokenRow::filter_by_id(old_id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        if codec::decode_token_status(&row.status)? != TokenStatus::Active {
            return Err(StorageError::Conflict);
        }
        row.update()
            .status(codec::encode_token_status(TokenStatus::Revoked))
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        TokenRow::create()
            .id(new_token.id().as_str())
            .owner_id(new_token.owner().as_str())
            .name(new_token.name().as_str())
            .hash(codec::encode_hash(new_token.hash()))
            .status(codec::encode_token_status(new_token.status()))
            .created_at_unix(new_token.created_at_unix())
            .last_used_at_unix(new_token.last_used_at_unix())
            .trace_enabled(new_token.trace_enabled())
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn list_tokens(&self, owner: &UserId) -> Result<Vec<DownstreamToken>, StorageError> {
        let mut db = self.db();
        let mut rows = TokenRow::filter_by_owner_id(owner.as_str())
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        rows.sort_by(|left, right| left.id.cmp(&right.id));
        rows.into_iter().map(token_from_row).collect()
    }

    async fn touch_token(
        &self,
        id: &DownstreamKeyId,
        used_at_unix: u64,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = TokenRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        row.update()
            .last_used_at_unix(Some(used_at_unix))
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn set_member_role(
        &self,
        id: &UserId,
        role: ocp_kernel_accounts::Role,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = MemberRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        row.update()
            .role(codec::encode_role(role))
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn set_member_enabled(&self, id: &UserId, enabled: bool) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = MemberRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        row.update()
            .enabled(enabled)
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn set_member_trace_enabled(
        &self,
        id: &UserId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = MemberRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        row.update()
            .trace_enabled(enabled)
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn set_token_trace_enabled(
        &self,
        id: &DownstreamKeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = TokenRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        row.update()
            .trace_enabled(enabled)
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use ocp_kernel_accounts::{PlaintextToken, Role, hash_token};
    use ocp_storage_contract::StorageError;

    fn fixture_member() -> Member {
        Member::new(
            UserId::new("alice"),
            "clerk_alice".to_owned(),
            "alice@example.com".to_owned(),
            "Alice".to_owned(),
            Role::Member,
            true,
            None,
        )
        .expect("valid member")
    }

    fn fixture_token(owner: &UserId) -> DownstreamToken {
        let plaintext =
            PlaintextToken::new(format!("ocp_{}", "a".repeat(32))).expect("valid token shape");
        DownstreamToken::new(
            DownstreamKeyId::new("tok-1"),
            owner.clone(),
            TokenName::new("laptop").expect("valid name"),
            hash_token(&plaintext),
            TokenStatus::Active,
            1_000,
            None,
        )
    }

    async fn corrupt(storage: &SqlStorage, sql: &str) {
        let mut db = storage.db();
        toasty::sql::query(sql)
            .exec(&mut db)
            .await
            .expect("raw corrupting update");
    }

    #[tokio::test]
    async fn corrupt_member_row_fails_closed_as_unavailable() {
        let storage = SqlStorage::in_memory().await.expect("schema");
        storage
            .upsert_member(&fixture_member())
            .await
            .expect("seed member");
        corrupt(
            &storage,
            "UPDATE members SET role = 'bogus' WHERE id = 'alice'",
        )
        .await;
        let found = storage.find_member(&UserId::new("alice")).await;
        assert!(
            matches!(found, Err(StorageError::Unavailable)),
            "case=corrupt_member_role"
        );
        let listed = storage.list_members().await;
        assert!(
            matches!(listed, Err(StorageError::Unavailable)),
            "case=corrupt_member_list"
        );
    }

    #[tokio::test]
    async fn corrupt_token_row_fails_closed_as_unavailable() {
        let storage = SqlStorage::in_memory().await.expect("schema");
        let owner = UserId::new("alice");
        storage
            .upsert_member(&fixture_member())
            .await
            .expect("seed member");
        storage
            .create_token(&fixture_token(&owner))
            .await
            .expect("seed token");
        corrupt(&storage, "UPDATE tokens SET name = '' WHERE id = 'tok-1'").await;
        let listed = storage.list_tokens(&owner).await;
        assert!(
            matches!(listed, Err(StorageError::Unavailable)),
            "case=corrupt_token_name"
        );
    }
}
