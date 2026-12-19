//! Member request-history assembly with cursor pagination.
//!
//! `docs/specs/console/04-usage-views.md`: rows are individual usage records
//! newest first; filters for model, status, token, and date range persist in
//! the URL. Metadata only — no prompt or completion content exists in records.

use std::collections::BTreeMap;

use ocp_kernel_metering::UsageStatus;
use ocp_pipeline_core::ProtocolFamily;

use crate::live_requests::LiveRequest;

/// One request-history row; every field is record metadata (plus optional traced request body).
#[derive(Clone)]
pub struct RequestRow {
    /// Usage record id.
    pub id: String,
    /// Record timestamp in unix ms.
    pub timestamp_ms: u64,
    /// Completion state.
    pub status: UsageStatus,
    /// Upstream provider id.
    pub provider: String,
    /// Requested model when observed.
    pub model: Option<String>,
    /// Protocol family.
    pub protocol: ProtocolFamily,
    /// Input tokens when observed.
    pub input_tokens: Option<u64>,
    /// Output tokens when observed.
    pub output_tokens: Option<u64>,
    /// Reasoning tokens when observed.
    pub reasoning_tokens: Option<u64>,
    /// Cache-read tokens when observed.
    pub cache_read_tokens: Option<u64>,
    /// Cache-write tokens when observed.
    pub cache_write_tokens: Option<u64>,
    /// Cost estimate in micro-USD when reported.
    pub cost_micro_usd: Option<u64>,
    /// Billing source tag when reported.
    pub billing_source: Option<String>,
    /// Total latency in ms.
    pub latency_ms: u64,
    /// Time to first byte in ms when observed.
    pub first_byte_ms: Option<u64>,
    /// Tokens per second during generation when observed.
    pub tps: Option<f64>,
    /// Downstream key id for token-name joins.
    pub downstream_key_id: String,
    /// Token name joined from the member's token list.
    pub token_name: Option<String>,
    /// Opaque upstream session id (never key material).
    pub session_id: String,
    /// Opaque upstream pool key id the request routed through.
    pub upstream_key_id: String,
    /// Captured request body when tracing is enabled.
    pub request_body: Option<String>,
    /// Captured response body when tracing is enabled.
    pub response_body: Option<String>,
}

impl RequestRow {
    /// Builds a row from one live request entry.
    pub(crate) fn from_live(entry: &LiveRequest, token_name: Option<String>) -> Self {
        let tps = match (entry.first_byte_ms, entry.output_tokens) {
            (Some(fb), Some(out)) if entry.total_ms > fb => {
                Some((out as f64) * 1_000.0 / ((entry.total_ms - fb) as f64))
            }
            _ => None,
        };
        Self {
            id: entry.id.clone(),
            timestamp_ms: entry.timestamp_unix_ms,
            status: entry.status,
            provider: entry.provider.clone(),
            model: entry.model.clone(),
            protocol: entry.protocol,
            input_tokens: entry.input_tokens,
            output_tokens: entry.output_tokens,
            reasoning_tokens: entry.reasoning_tokens,
            cache_read_tokens: entry.cache_read_tokens,
            cache_write_tokens: entry.cache_write_tokens,
            cost_micro_usd: entry.cost_micro_usd,
            billing_source: entry.billing_source.clone(),
            latency_ms: entry.total_ms,
            first_byte_ms: entry.first_byte_ms,
            tps,
            downstream_key_id: entry.downstream_key_id.as_str().to_owned(),
            token_name,
            session_id: entry.session_id.clone(),
            upstream_key_id: entry.upstream_key_id.as_str().to_owned(),
            request_body: entry.request_body.clone(),
            response_body: entry.response_body.clone(),
        }
    }

    /// Re-joins the token name from a key-id map.
    pub(crate) fn with_token_lookup(mut self, names: &BTreeMap<String, String>) -> Self {
        self.token_name = names.get(&self.downstream_key_id).cloned();
        self
    }
}

/// URL-persisted request-history filters.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RequestFilters {
    /// Exact model filter.
    pub model: Option<String>,
    /// Completion status filter.
    pub status: Option<UsageStatus>,
    /// Downstream key id filter.
    pub token: Option<String>,
    /// Inclusive window start in unix ms.
    pub from_ms: Option<u64>,
    /// Exclusive window end in unix ms.
    pub to_ms: Option<u64>,
    /// Upstream pool key id filter (admin drill-downs only — the member
    /// history surface never exposes it).
    pub upstream_key: Option<String>,
}

impl RequestFilters {
    /// Returns whether one row passes every active filter.
    pub fn matches(&self, row: &RequestRow) -> bool {
        if let Some(model) = &self.model
            && row.model.as_deref() != Some(model.as_str())
        {
            return false;
        }
        if let Some(status) = self.status
            && row.status != status
        {
            return false;
        }
        if let Some(token) = &self.token
            && row.downstream_key_id != *token
        {
            return false;
        }
        if let Some(from) = self.from_ms
            && row.timestamp_ms < from
        {
            return false;
        }
        if let Some(to) = self.to_ms
            && row.timestamp_ms >= to
        {
            return false;
        }
        if let Some(key) = &self.upstream_key
            && row.upstream_key_id != *key
        {
            return false;
        }
        true
    }
}

/// One paginated history page.
pub struct HistoryPage {
    /// Rows newest-first.
    pub rows: Vec<RequestRow>,
    /// Opaque cursor for the next page; absent when the scan is exhausted.
    pub next_cursor: Option<String>,
    /// Model ids observed in the scan, for filter options.
    pub models: Vec<String>,
    /// Token ids and names observed, for filter options.
    pub tokens: Vec<(String, String)>,
}

/// Encodes a cursor as `<timestamp_ms>:<record id>` of the last emitted row.
///
/// Cursors are opaque to clients but plain ASCII; both parts are validated
/// on parse and a malformed cursor restarts from the newest record rather
/// than erroring, because filter state lives in the URL and cursors are
/// disposable navigation aids.
pub(crate) fn encode_cursor(row: &RequestRow) -> String {
    format!("{}:{}", row.timestamp_ms, row.id)
}

/// Parses a cursor, returning `None` for malformed input.
pub(crate) fn parse_cursor(cursor: &str) -> Option<(u64, &str)> {
    let (timestamp, id) = cursor.split_once(':')?;
    let timestamp = timestamp.parse::<u64>().ok()?;
    if id.is_empty() || id.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    Some((timestamp, id))
}

/// Paginates newest-first rows: rows older than the cursor position.
pub(crate) fn paginate(
    rows: Vec<RequestRow>,
    filters: &RequestFilters,
    cursor: Option<&str>,
    limit: usize,
) -> (Vec<RequestRow>, Option<String>) {
    let filtered: Vec<RequestRow> = rows
        .into_iter()
        .filter(|row| filters.matches(row))
        .collect();
    let start = match cursor.and_then(parse_cursor) {
        Some((ts, id)) => filtered
            .iter()
            .position(|row| row.timestamp_ms == ts && row.id == id)
            .map(|pos| pos + 1)
            .unwrap_or(0),
        None => 0,
    };
    let page: Vec<RequestRow> = filtered.into_iter().skip(start).take(limit + 1).collect();
    let has_more = page.len() > limit;
    let rows: Vec<RequestRow> = page.into_iter().take(limit).collect();
    let next_cursor = if has_more {
        rows.last().map(encode_cursor)
    } else {
        None
    };
    (rows, next_cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, ts: u64) -> RequestRow {
        RequestRow {
            id: id.to_owned(),
            timestamp_ms: ts,
            status: UsageStatus::Completed,
            provider: "opencode-go".to_owned(),
            model: Some("kimi-k3".to_owned()),
            protocol: ProtocolFamily::AnthropicMessages,
            input_tokens: Some(1),
            output_tokens: Some(1),
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            cost_micro_usd: None,
            billing_source: None,
            latency_ms: 10,
            first_byte_ms: None,
            tps: None,
            downstream_key_id: "key1".to_owned(),
            token_name: None,
            session_id: "ses".to_owned(),
            upstream_key_id: "uk1".to_owned(),
            request_body: None,
            response_body: None,
        }
    }

    #[test]
    fn cursor_roundtrip_and_malformed_restart() {
        let r = row("req_abc", 42);
        let cursor = encode_cursor(&r);
        assert_eq!(
            parse_cursor(&cursor),
            Some((42, "req_abc")),
            "case=roundtrip"
        );
        let cases = ["", "abc", "1:", "x:y", "1:has space"];
        for case in cases {
            assert_eq!(parse_cursor(case), None, "case={case}");
        }
    }

    #[test]
    fn pagination_walks_pages_without_overlap() {
        let rows: Vec<RequestRow> = (0..5u64)
            .map(|i| row(&format!("req_{i}"), 100 - i * 10))
            .collect();
        let (page1, cursor) = paginate(rows.clone(), &RequestFilters::default(), None, 2);
        assert_eq!(page1.len(), 2, "case=page1 len");
        assert_eq!(page1[0].id, "req_0");
        let cursor = cursor.expect("more pages exist");
        let (page2, cursor) = paginate(rows.clone(), &RequestFilters::default(), Some(&cursor), 2);
        assert_eq!(page2[0].id, "req_2", "case=page2 starts after page1");
        let (page3, cursor) = paginate(
            rows,
            &RequestFilters::default(),
            Some(&cursor.expect("cursor")),
            2,
        );
        assert_eq!(page3.len(), 1, "case=last page partial");
        assert_eq!(page3[0].id, "req_4");
        assert_eq!(cursor, None, "case=exhausted");
    }

    #[test]
    fn filters_apply_to_all_dimensions() {
        let mut rows = vec![row("a", 100), row("b", 90)];
        rows[1].model = Some("glm-5.3".to_owned());
        rows[1].status = UsageStatus::Failed;
        let filters = RequestFilters {
            model: Some("glm-5.3".to_owned()),
            ..Default::default()
        };
        let (page, _) = paginate(rows.clone(), &filters, None, 10);
        assert_eq!(page.len(), 1, "case=model filter");
        let filters = RequestFilters {
            status: Some(UsageStatus::Completed),
            ..Default::default()
        };
        let (page, _) = paginate(rows.clone(), &filters, None, 10);
        assert_eq!(page.len(), 1, "case=status filter");
        assert_eq!(page[0].id, "a");
        let filters = RequestFilters {
            from_ms: Some(95),
            ..Default::default()
        };
        let (page, _) = paginate(rows, &filters, None, 10);
        assert_eq!(page.len(), 1, "case=date filter");
    }

    #[test]
    fn request_row_from_live_preserves_trace_bodies() {
        let entry = LiveRequest {
            id: "req-trace".to_owned(),
            timestamp_unix_ms: 100,
            user_id: ocp_kernel_accounts::UserId::new("u1"),
            downstream_key_id: ocp_kernel_accounts::DownstreamKeyId::new("k1"),
            upstream_key_id: ocp_kernel_keypool::KeyId::new("uk1"),
            session_id: "ses".to_owned(),
            provider: "opencode-go".to_owned(),
            protocol: ProtocolFamily::AnthropicMessages,
            model: Some("kimi-k3".to_owned()),
            input_tokens: Some(10),
            output_tokens: Some(20),
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            cost_micro_usd: None,
            billing_source: None,
            allowance: None,
            status: UsageStatus::Completed,
            first_byte_ms: Some(10),
            total_ms: 100,
            request_body: Some(r#"{"prompt":"hi"}"#.to_owned()),
            response_body: Some(r#"{"id":"resp-1"}"#.to_owned()),
        };
        let row = RequestRow::from_live(&entry, Some("laptop".to_owned()));
        assert_eq!(row.request_body.as_deref(), Some(r#"{"prompt":"hi"}"#));
        assert_eq!(row.response_body.as_deref(), Some(r#"{"id":"resp-1"}"#));
    }
}
