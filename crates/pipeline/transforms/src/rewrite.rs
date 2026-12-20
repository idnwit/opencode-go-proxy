// roadmap: RM-A3
//! Upstream-direction URL, header, and targeted body rewrite.
//!
//! Implements the rewrite stage of `docs/architecture/02-transform-pipeline.md`
//! against the header rules of `docs/specs/core/01-downstream-api.md`:
//!
//! - the request path gains the upstream base path prefix,
//! - `Authorization` is replaced with the upstream key, or stripped when no
//!   upstream key is configured,
//! - `User-Agent` is replaced with the proxy agent plus the client's agent,
//! - Chat Completions bodies gain `stream_options.include_usage` when missing.
//!
//! Anything unparseable forwards byte-identical: rewrite is best-effort and
//! never blocks forwarding.

use ocp_pipeline_core::{
    Action, BodyChunk, Direction, Frame, HeaderBlock, ProtocolFamily, Transform, TransformContext,
};

use crate::usage_edit::inject_include_usage;

/// Static configuration for the upstream-direction rewrite transform.
pub struct IngressRewriteConfig {
    upstream_path_prefix: String,
    user_agent: String,
    inject_include_usage: bool,
}

impl IngressRewriteConfig {
    /// Creates rewrite configuration for one upstream base path and proxy identity.
    ///
    /// `upstream_path_prefix` is the path component of the upstream base URL
    /// (for example `/inference/go`, or empty); it is prepended to the
    /// downstream path suffix once.
    pub fn new(
        upstream_path_prefix: String,
        user_agent: String,
        inject_include_usage: bool,
    ) -> Self {
        Self {
            upstream_path_prefix,
            user_agent,
            inject_include_usage,
        }
    }

    /// Returns the upstream path prefix used by URL rewriting.
    pub fn upstream_path_prefix(&self) -> &str {
        &self.upstream_path_prefix
    }

    /// Returns the proxy user-agent prefix.
    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }

    /// Returns whether Chat Completions usage injection is enabled.
    pub fn inject_include_usage(&self) -> bool {
        self.inject_include_usage
    }
}

/// Upstream-direction URL, header, and targeted body rewrite transform.
pub struct IngressRewrite {
    config: IngressRewriteConfig,
}

impl IngressRewrite {
    /// Creates a stateless ingress rewrite transform.
    pub fn new(config: IngressRewriteConfig) -> Self {
        Self { config }
    }
}

impl Transform for IngressRewrite {
    fn transform(&mut self, frame: Frame, context: &TransformContext) -> Vec<Action> {
        if context.direction() != Direction::DownstreamToUpstream {
            return vec![Action::Forward(frame)];
        }
        match frame {
            Frame::Headers(headers) => {
                match rewrite_head(headers.as_bytes(), context, &self.config) {
                    Some(rewritten) => vec![Action::Replace(Frame::Headers(
                        HeaderBlock::from_bytes(rewritten),
                    ))],
                    None => vec![Action::Forward(Frame::Headers(headers))],
                }
            }
            Frame::BodyChunk(chunk) => {
                vec![self.rewrite_body(chunk, context)]
            }
            Frame::ServerSentEvent(event) => vec![Action::Forward(Frame::ServerSentEvent(event))],
        }
    }
}

impl IngressRewrite {
    /// Applies the one sanctioned body edit: `stream_options.include_usage`
    /// injection for Chat Completions.
    ///
    /// The edit applies only when the chunk is one complete JSON document.
    /// Request bodies split across chunks forward unchanged — the transform
    /// contract has no end-of-stream signal, so reassembly is impossible
    /// here. (`TBD:` frame granularity in the architecture doc.)
    fn rewrite_body(&self, chunk: BodyChunk, context: &TransformContext) -> Action {
        let eligible = self.config.inject_include_usage()
            && context.protocol() == ProtocolFamily::OpenAiChatCompletions;
        if !eligible {
            return Action::Forward(Frame::BodyChunk(chunk));
        }
        match inject_include_usage(chunk.as_bytes()) {
            Some(edited) => Action::Replace(Frame::BodyChunk(BodyChunk::from_bytes(edited))),
            None => Action::Forward(Frame::BodyChunk(chunk)),
        }
    }
}

/// Rewrites one request head block, returning `None` when the bytes are not
/// a parseable HTTP/1-style head — malformed input forwards byte-identical.
///
/// The rebuilt head uses CRLF line endings uniformly. Header lines that are
/// not rewritten are preserved verbatim, in order.
fn rewrite_head(
    bytes: &[u8],
    context: &TransformContext,
    config: &IngressRewriteConfig,
) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let head_end = text
        .find("\r\n\r\n")
        .map(|p| p + 4)
        .or_else(|| text.find("\n\n").map(|p| p + 2))?;
    if head_end != text.len() {
        // Trailing bytes after the head terminator are not expected in one
        // headers frame; treat as malformed and pass through.
        return None;
    }
    let mut lines = text[..head_end].lines();
    let request_line = lines.next()?;
    let mut parts = request_line.split(' ');
    let method = parts.next()?;
    let target = parts.next()?;
    let version = parts.next()?;
    if !target.starts_with('/') || !version.starts_with("HTTP/") {
        return None;
    }

    let mut out = String::with_capacity(bytes.len() + 128);
    out.push_str(method);
    out.push(' ');
    out.push_str(&rewrite_target(target, config.upstream_path_prefix()));
    out.push(' ');
    out.push_str(version);
    out.push_str("\r\n");

    let mut state = RewriteState::default();
    for line in lines {
        rewrite_header_line(line, context, config, &mut out, &mut state);
    }
    if !state.saw_authorization
        && let Some(secret) = context.authorization()
    {
        out.push_str("Authorization: ");
        out.push_str(secret.expose());
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    Some(out.into_bytes())
}

/// Which managed headers the inbound head already carried.
///
/// Session headers are absent here deliberately: upstream session injection
/// is the provider adapter's structural behavior (`docs/architecture/07-provider-plugging.md`),
/// carried by the upstream contract's session field rather than by header
/// rewriting — the header-level logic that once lived here never reached the
/// wire because the structured contract re-injects it downstream of parsing.
#[derive(Default)]
struct RewriteState {
    saw_authorization: bool,
}

/// Rewrites or preserves one header line of the request head.
///
/// Managed headers follow the rules of `docs/specs/core/01-downstream-api.md`;
/// everything else is preserved verbatim, in order.
fn rewrite_header_line(
    line: &str,
    context: &TransformContext,
    config: &IngressRewriteConfig,
    out: &mut String,
    state: &mut RewriteState,
) {
    if line.is_empty() {
        return;
    }
    let Some((name, value)) = line.split_once(':') else {
        // Not a `name: value` header line; preserve verbatim.
        push_line(out, line);
        return;
    };
    match name.trim().to_ascii_lowercase().as_str() {
        "authorization" => rewrite_authorization(name, context, out, state),
        "user-agent" => rewrite_user_agent(name, value, config, out),
        _ => push_line(out, line),
    }
}

/// Appends one line plus its CRLF terminator.
fn push_line(out: &mut String, line: &str) {
    out.push_str(line);
    out.push_str("\r\n");
}

/// Replaces `Authorization` with the upstream key, or strips it when no
/// upstream key is configured — downstream credentials never leak upstream.
fn rewrite_authorization(
    name: &str,
    context: &TransformContext,
    out: &mut String,
    state: &mut RewriteState,
) {
    let Some(secret) = context.authorization() else {
        return;
    };
    state.saw_authorization = true;
    out.push_str(name);
    out.push_str(": ");
    out.push_str(secret.expose());
    out.push_str("\r\n");
}

/// Replaces `User-Agent` with the proxy agent plus the client's agent.
fn rewrite_user_agent(name: &str, value: &str, config: &IngressRewriteConfig, out: &mut String) {
    out.push_str(name);
    out.push_str(": ");
    out.push_str(config.user_agent());
    let client_agent = value.trim();
    if !client_agent.is_empty() {
        // TBD in the spec: exact chained user-agent format.
        // Chosen: `<proxy-agent> <client-agent>` space-joined.
        out.push(' ');
        out.push_str(client_agent);
    }
    out.push_str("\r\n");
}

/// Maps the downstream path suffix onto the upstream base path.
fn rewrite_target(target: &str, prefix: &str) -> String {
    let prefix = prefix.trim_end_matches('/');
    if prefix.is_empty() {
        return target.to_owned();
    }
    let mut out = String::with_capacity(prefix.len() + target.len());
    out.push_str(prefix);
    out.push_str(target);
    out
}
