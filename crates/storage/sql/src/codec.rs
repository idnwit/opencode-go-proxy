use std::collections::{BTreeMap, BTreeSet};

use ocp_kernel_accounts::{Role, TokenHash, TokenStatus};
use ocp_kernel_keypool::DisableReason;
use ocp_kernel_metering::UsageStatus;
use ocp_kernel_quota::{Dimension, ModelId, QuotaBound, QuotaPolicy};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::StorageError;

const HEX: &[u8; 16] = b"0123456789abcdef";

pub(crate) fn encode_hash(hash: &TokenHash) -> String {
    let mut encoded = String::with_capacity(64);
    for byte in hash.as_bytes() {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

pub(crate) fn decode_hash(encoded: &str) -> Result<TokenHash, StorageError> {
    let bytes = encoded.as_bytes();
    if bytes.len() != 64 {
        return Err(StorageError::Unavailable);
    }
    let mut decoded = [0u8; 32];
    for (index, pair) in bytes.chunks_exact(2).enumerate() {
        let high = hex_nibble(pair[0]).ok_or(StorageError::Unavailable)?;
        let low = hex_nibble(pair[1]).ok_or(StorageError::Unavailable)?;
        decoded[index] = (high << 4) | low;
    }
    Ok(TokenHash::from_bytes(decoded))
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn encode_role(role: Role) -> &'static str {
    match role {
        Role::Member => "member",
        Role::Admin => "admin",
    }
}

pub(crate) fn decode_role(encoded: &str) -> Result<Role, StorageError> {
    match encoded {
        "member" => Ok(Role::Member),
        "admin" => Ok(Role::Admin),
        _ => Err(StorageError::Unavailable),
    }
}

pub(crate) fn encode_token_status(status: TokenStatus) -> &'static str {
    match status {
        TokenStatus::Active => "active",
        TokenStatus::Revoked => "revoked",
    }
}

pub(crate) fn decode_token_status(encoded: &str) -> Result<TokenStatus, StorageError> {
    match encoded {
        "active" => Ok(TokenStatus::Active),
        "revoked" => Ok(TokenStatus::Revoked),
        _ => Err(StorageError::Unavailable),
    }
}

pub(crate) fn encode_protocol(protocol: ProtocolFamily) -> &'static str {
    match protocol {
        ProtocolFamily::AnthropicMessages => "messages",
        ProtocolFamily::OpenAiResponses => "responses",
        ProtocolFamily::OpenAiChatCompletions => "chat-completions",
    }
}

pub(crate) fn decode_protocol(encoded: &str) -> Result<ProtocolFamily, StorageError> {
    match encoded {
        "messages" => Ok(ProtocolFamily::AnthropicMessages),
        "responses" => Ok(ProtocolFamily::OpenAiResponses),
        "chat-completions" => Ok(ProtocolFamily::OpenAiChatCompletions),
        _ => Err(StorageError::Unavailable),
    }
}

pub(crate) fn encode_usage_status(status: UsageStatus) -> &'static str {
    match status {
        UsageStatus::Completed => "completed",
        UsageStatus::Incomplete => "incomplete",
        UsageStatus::Failed => "failed",
    }
}

pub(crate) fn decode_usage_status(encoded: &str) -> Result<UsageStatus, StorageError> {
    match encoded {
        "completed" => Ok(UsageStatus::Completed),
        "incomplete" => Ok(UsageStatus::Incomplete),
        "failed" => Ok(UsageStatus::Failed),
        _ => Err(StorageError::Unavailable),
    }
}

pub(crate) fn encode_policy(policy: &QuotaPolicy) -> String {
    policy
        .iter()
        .map(|(dimension, bound)| {
            let (kind, model) = match dimension {
                Dimension::CostTotal => ("cost_total", ""),
                Dimension::CostModel(model) => ("cost_model", model.as_str()),
            };
            let bound = match bound {
                QuotaBound::Unlimited => "unlimited".to_owned(),
                QuotaBound::Finite(value) => format!("finite:{value}"),
            };
            format!("{kind}\t{model}\t{bound}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Decodes a stored policy.
///
/// Token dimensions written before quota became cost-only are checked for
/// shape and then ignored (`docs/specs/console/02-quota.md`); the next policy
/// write drops them.
pub(crate) fn decode_policy(encoded: &str) -> Result<QuotaPolicy, StorageError> {
    if encoded.is_empty() {
        return Ok(QuotaPolicy::empty());
    }
    let mut seen = BTreeSet::new();
    let mut dimensions = BTreeMap::new();
    for line in encoded.split('\n') {
        let (kind, model, bound) = split_policy_line(line)?;
        let bound = decode_bound(bound)?;
        if !seen.insert((kind, model)) {
            return Err(StorageError::Unavailable);
        }
        if let Some(dimension) = decode_dimension(kind, model)? {
            dimensions.insert(dimension, bound);
        }
    }
    Ok(QuotaPolicy::from_dimensions(dimensions))
}

fn split_policy_line(line: &str) -> Result<(&str, &str, &str), StorageError> {
    let mut fields = line.split('\t');
    match (fields.next(), fields.next(), fields.next(), fields.next()) {
        (Some(kind), Some(model), Some(bound), None) => Ok((kind, model, bound)),
        _ => Err(StorageError::Unavailable),
    }
}

/// Decodes one dimension; `None` is a well-formed legacy token dimension.
fn decode_dimension(kind: &str, model: &str) -> Result<Option<Dimension>, StorageError> {
    let exact_model = || ModelId::new(model).map_err(|_| StorageError::Unavailable);
    match kind {
        "cost_total" if model.is_empty() => Ok(Some(Dimension::CostTotal)),
        "cost_model" => exact_model().map(|id| Some(Dimension::CostModel(id))),
        "tokens_total" if model.is_empty() => Ok(None),
        "tokens_model" => exact_model().map(|_| None),
        _ => Err(StorageError::Unavailable),
    }
}

fn decode_bound(encoded: &str) -> Result<QuotaBound, StorageError> {
    if encoded == "unlimited" {
        return Ok(QuotaBound::Unlimited);
    }
    let value = encoded
        .strip_prefix("finite:")
        .ok_or(StorageError::Unavailable)?;
    value
        .parse::<u64>()
        .map(QuotaBound::Finite)
        .map_err(|_| StorageError::Unavailable)
}

pub(crate) fn encode_disable_cause(cause: Option<DisableReason>) -> Option<&'static str> {
    match cause {
        None => None,
        Some(DisableReason::Manual) => Some("manual"),
        Some(DisableReason::InvalidCredential) => Some("invalid_credential"),
    }
}

pub(crate) fn decode_disable_cause(
    enabled: bool,
    encoded: Option<&str>,
) -> Result<Option<DisableReason>, StorageError> {
    match (enabled, encoded) {
        (true, None) => Ok(None),
        (true, Some(_)) => Err(StorageError::Unavailable),
        (false, None) => Ok(Some(DisableReason::Manual)),
        (false, Some("manual")) => Ok(Some(DisableReason::Manual)),
        (false, Some("invalid_credential")) => Ok(Some(DisableReason::InvalidCredential)),
        (false, Some(_)) => Err(StorageError::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_token_dimensions_are_ignored_on_read() {
        let kept = "cost_total\t\tfinite:50\ncost_model\tkimi-k3\tunlimited";
        let cases = [
            (
                "mixed",
                "tokens_total\t\tfinite:9\ntokens_model\tkimi-k3\tunlimited\ncost_total\t\tfinite:50\ncost_model\tkimi-k3\tunlimited",
                kept,
            ),
            ("token-only", "tokens_total\t\tfinite:9", ""),
            ("cost-only", kept, kept),
        ];
        for (case, stored, want) in cases {
            let policy = decode_policy(stored).expect("legacy policy opens");
            assert_eq!(encode_policy(&policy), want, "case={case}");
        }
    }

    #[test]
    fn malformed_legacy_token_dimensions_fail_closed() {
        for stored in [
            "tokens_total\tkimi-k3\tfinite:9",
            "tokens_model\t\tfinite:9",
            "tokens_total\t\tfinite:x",
            "tokens_total\t\t9",
            "tokens_total\t",
            "tokens_total\t\tfinite:9\textra",
            "tokens_total\t\tfinite:9\ntokens_total\t\tfinite:9",
            "tokens_other\t\tfinite:9",
        ] {
            assert_eq!(
                decode_policy(stored).err(),
                Some(StorageError::Unavailable),
                "case={stored:?}"
            );
        }
    }
}
