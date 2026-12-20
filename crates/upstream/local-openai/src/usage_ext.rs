// roadmap: RM-B4
//! Local-openai usage extraction extension: the provider-native payload is
//! already protocol-standard and no cost/billing vocabulary exists.

use ocp_pipeline_transforms::UsageExtension;

/// Identity usage extension. It exists so per-provider assembly stays
/// explicit; every method uses the trait's no-op default because the spec
/// defines no provider-specific token or cost extension.
pub struct LocalOpenAiUsageExtension;

impl UsageExtension for LocalOpenAiUsageExtension {}
