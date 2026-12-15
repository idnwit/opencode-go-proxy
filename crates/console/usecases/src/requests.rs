//! Member request-history assembly with cursor pagination.
//!
//! `docs/specs/console/04-usage-views.md`: rows are individual usage records
//! newest first; filters for model, status, token, and date range persist in
//! the URL. Metadata only — no prompt or completion content exists in records.

use std::collections::BTreeMap;

use ocp_kernel_metering::{UsageRecord, UsageStatus};
use ocp_pipeline_core::ProtocolFamily;

/// One request-history row; every field is record metadata.
#[derive(Clone)]
pub struct RequestRow {
    /// Usage record id.
    pub id: String,
    /// Record timestamp in unix ms.
    pub timestamp_ms: u64,
    /// Completion state.
    pub status: UsageStatus,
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
    /// Cost estimate in micro-USD when reported.
    pub cost_micro_usd: Option<u64>,
    /// Total latency in ms.
    pub latency_ms: u64,
    /// Time to first byte in ms when observed.
    pub first_byte_ms: Option<u64>,
    /// Downstream key id for token-name joins.
    pub downstream_key_id: String,
    /// Token name joined from the member's token list.
    pub token_name: Option<String>,
    /// Opaque upstream session id (never key material).
    pub session_id: String,
}

impl RequestRow {
    /// Builds a row from one usage record.
    pub(crate) fn from_record(record: &UsageRecord, token_name: Option<String>) -> Self {
        Self {
            id: record.id().as_str().to_owned(),
            timestamp_ms: record.timestamp_unix_ms(),
            status: record.status(),
            model: record.model().map(str::to_owned),
            protocol: record.protocol(),
            input_tokens: record.input_tokens(),
            output_tokens: record.output_tokens(),
            reasoning_tokens: record.reasoning_tokens(),
            cache_read_tokens: record.cache_read_tokens(),
            cost_micro_usd: record.cost().map(|cost| cost.value()),
            latency_ms: record.total_ms(),
            first_byte_ms: record.first_byte_ms(),
            downstream_key_id: record.attribution().downstream_key_id().as_str().to_owned(),
            token_name,
            session_id: record.attribution().session_id().as_str().to_owned(),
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
            model: Some("kimi-k3".to_owned()),
            protocol: ProtocolFamily::AnthropicMessages,
            input_tokens: Some(1),
            output_tokens: Some(1),
            reasoning_tokens: None,
            cache_read_tokens: None,
            cost_micro_usd: None,
            latency_ms: 10,
            first_byte_ms: None,
            downstream_key_id: "key1".to_owned(),
            token_name: None,
            session_id: "ses".to_owned(),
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
}
