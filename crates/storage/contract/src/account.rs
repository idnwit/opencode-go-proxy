//! Account and token persistence port.

use std::future::Future;

use ocp_kernel_accounts::{DownstreamKeyId, DownstreamToken, Member, Role, TokenHash, UserId};

use crate::error::StorageError;

/// Account and token persistence port.
pub trait AccountStore {
    /// Finds the enabled member and token metadata for one token hash.
    fn find_token(
        &self,
        hash: &TokenHash,
    ) -> impl Future<Output = Result<Option<(Member, DownstreamToken)>, StorageError>> + Send;
    /// Reads one member by id, including disabled members.
    fn find_member(
        &self,
        id: &UserId,
    ) -> impl Future<Output = Result<Option<Member>, StorageError>> + Send;
    /// Lists all members in deterministic id order.
    fn list_members(&self) -> impl Future<Output = Result<Vec<Member>, StorageError>> + Send;
    /// Creates or updates a member provisioned from console identity.
    ///
    /// Private quota policies have exactly one source of truth: the
    /// [`QuotaStore`] port. When the upserted member carries a private policy
    /// it syncs into that store as if set through it; a member carrying no
    /// policy leaves any existing policy unchanged, because provisioning
    /// upserts are unconditional and must never clear operator-set policies.
    /// Member reads always reflect the policy store, so the two views can
    /// never disagree.
    fn upsert_member(
        &self,
        member: &Member,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Stores newly created token metadata.
    fn create_token(
        &self,
        token: &DownstreamToken,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Revokes one token immediately for new requests.
    fn revoke_token(
        &self,
        id: &DownstreamKeyId,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Atomically revokes `old_id` and stores `new_token`.
    ///
    /// Fails with [`StorageError::NotFound`] if `old_id` does not exist, or
    /// [`StorageError::Conflict`] if `old_id` is already revoked or
    /// `new_token` collides on id or hash (leaving `old_id` active).
    fn replace_token(
        &self,
        old_id: &DownstreamKeyId,
        new_token: &DownstreamToken,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Lists one member's token metadata.
    fn list_tokens(
        &self,
        owner: &UserId,
    ) -> impl Future<Output = Result<Vec<DownstreamToken>, StorageError>> + Send;
    /// Marks a token as used without storing key material.
    fn touch_token(
        &self,
        id: &DownstreamKeyId,
        used_at_unix: u64,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Sets the console role for one member.
    ///
    /// The absent member fails with [`StorageError::NotFound`]. Role guard
    /// rules (self-demotion, last active admin) belong to the use-case layer.
    fn set_member_role(
        &self,
        id: &UserId,
        role: Role,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Sets whether one member is enabled for console and inference.
    ///
    /// The absent member fails with [`StorageError::NotFound`]. Enablement
    /// guard rules belong to the use-case layer.
    fn set_member_enabled(
        &self,
        id: &UserId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Sets whether request/response tracing is enabled for one member.
    ///
    /// The absent member fails with [`StorageError::NotFound`].
    fn set_member_trace_enabled(
        &self,
        id: &UserId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Sets whether request/response tracing is enabled for one token.
    ///
    /// The absent token fails with [`StorageError::NotFound`].
    fn set_token_trace_enabled(
        &self,
        id: &DownstreamKeyId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
}
