#![doc = include_str!("../README.md")]

use ocp_pipeline_core::{Action, Frame, Transform, TransformContext};

/// Static configuration for the upstream-direction rewrite transform.
pub struct IngressRewriteConfig {
    upstream_path_prefix: String,
    user_agent: String,
    inject_include_usage: bool,
}

impl IngressRewriteConfig {
    /// Creates rewrite configuration for one upstream base path and proxy identity.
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

    /// Returns the transform configuration.
    pub fn config(&self) -> &IngressRewriteConfig {
        &self.config
    }
}

impl Transform for IngressRewrite {
    fn transform(&mut self, frame: Frame, context: &TransformContext) -> Vec<Action> {
        let _ = (frame, context);
        todo!()
    }
}

/// Downstream-direction partial parser that meters while preserving bytes.
pub struct EgressMetering {
    seen_terminal_usage: bool,
}

impl EgressMetering {
    /// Creates an empty per-stream metering transform.
    pub fn new() -> Self {
        Self {
            seen_terminal_usage: false,
        }
    }

    /// Returns whether terminal usage has already been observed in this stream.
    pub fn seen_terminal_usage(&self) -> bool {
        self.seen_terminal_usage
    }
}

impl Default for EgressMetering {
    fn default() -> Self {
        Self::new()
    }
}

impl Transform for EgressMetering {
    fn transform(&mut self, frame: Frame, context: &TransformContext) -> Vec<Action> {
        let _ = (frame, context);
        todo!()
    }
}
