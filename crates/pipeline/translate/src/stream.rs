//! Incremental Chat Completions stream → downstream protocol state machine.

use std::collections::BTreeMap;

use ocp_pipeline_core::{Frame, ProtocolFamily};
use ocp_pipeline_frames::{FrameDecoder, FrameDecoderMode};
use serde_json::Value;

use crate::TranslateError;
use crate::request_responses::{NamespaceToolMap, namespace_map_from_value};
use crate::response::chat_response_to_protocol_with_context;

/// Maximum bytes buffered for one translated non-streaming response.
pub const MAX_NONSTREAM_TRANSLATED_BODY: usize = 1024 * 1024;

#[derive(Default)]
pub(crate) struct ToolAccum {
    pub(crate) id: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) arguments: String,
}

/// Responses response-object configuration echoed from the downstream
/// request. The fields are metadata required by strict Responses clients;
/// they do not alter upstream generation.
#[derive(Clone)]
pub(crate) struct ResponsesResponseContext {
    pub(crate) parallel_tool_calls: Value,
    pub(crate) tool_choice: Value,
    pub(crate) tools: Value,
    pub(crate) namespace_tools: NamespaceToolMap,
}

impl Default for ResponsesResponseContext {
    fn default() -> Self {
        Self {
            parallel_tool_calls: Value::Bool(true),
            tool_choice: Value::String("auto".to_owned()),
            tools: Value::Array(Vec::new()),
            namespace_tools: NamespaceToolMap::default(),
        }
    }
}

/// One deterministic response translator for a single exchange.
///
/// In streaming mode input is the upstream Chat Completions SSE byte stream;
/// output is complete downstream SSE event blocks in emission order. In
/// non-streaming mode input is buffered to the explicit cap and translated at
/// `finish` — the architecture-sanctioned non-streaming translation buffer.
pub struct ChatStreamTranslator {
    protocol: ProtocolFamily,
    streaming: bool,
    decoder: Option<FrameDecoder>,
    nonstream_body: Vec<u8>,
    pub(crate) started: bool,
    pub(crate) terminal_sent: bool,
    pub(crate) id: String,
    pub(crate) model: String,
    pub(crate) created: Value,
    pub(crate) text: String,
    pub(crate) tools: BTreeMap<usize, ToolAccum>,
    pub(crate) finish_reason: Option<String>,
    pub(crate) usage: Option<Value>,
    pub(crate) anthropic: crate::stream_anthropic::AnthropicStreamState,
    pub(crate) responses: crate::stream_responses::ResponsesStreamState,
    pub(crate) responses_context: ResponsesResponseContext,
    responses_sequence: u64,
}

fn is_done(data: &[u8]) -> bool {
    data.iter()
        .filter(|b| !b.is_ascii_whitespace())
        .eq(b"[DONE]")
}

impl ChatStreamTranslator {
    /// Creates a translator targeting one downstream protocol family.
    pub fn new(protocol: ProtocolFamily, streaming: bool) -> Self {
        Self {
            protocol,
            streaming,
            decoder: streaming.then(|| FrameDecoder::new(FrameDecoderMode::ServerSentEvents)),
            nonstream_body: Vec::new(),
            started: false,
            terminal_sent: false,
            id: "translated".to_owned(),
            model: String::new(),
            created: Value::Null,
            text: String::new(),
            tools: BTreeMap::new(),
            finish_reason: None,
            usage: None,
            anthropic: Default::default(),
            responses: Default::default(),
            responses_context: Default::default(),
            responses_sequence: 0,
        }
    }

    /// Echoes Responses request configuration into terminal response objects.
    /// Malformed JSON leaves schema-valid defaults; request validation owns
    /// malformed-input rejection before upstream dispatch.
    pub fn with_request_body(mut self, body: &[u8]) -> Self {
        if self.protocol != ProtocolFamily::OpenAiResponses {
            return self;
        }
        let Ok(value) = serde_json::from_slice::<Value>(body) else {
            return self;
        };
        if let Some(value) = value.get("parallel_tool_calls") {
            self.responses_context.parallel_tool_calls = value.clone();
        }
        if let Some(value) = value.get("tool_choice") {
            self.responses_context.tool_choice = value.clone();
        }
        if let Some(value) = value.get("tools").filter(|tools| tools.is_array()) {
            self.responses_context.tools = value.clone();
            if let Ok(namespace_tools) = namespace_map_from_value(value) {
                self.responses_context.namespace_tools = namespace_tools;
            }
        }
        self
    }

    /// Accepts upstream bytes and returns zero or more downstream byte chunks.
    pub fn accept(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, TranslateError> {
        if !self.streaming {
            if self.nonstream_body.len().saturating_add(bytes.len()) > MAX_NONSTREAM_TRANSLATED_BODY
            {
                return Err(TranslateError::ResponseTooLarge);
            }
            self.nonstream_body.extend_from_slice(bytes);
            return Ok(Vec::new());
        }
        let frames = self
            .decoder
            .as_mut()
            .map(|decoder| decoder.accept(bytes))
            .unwrap_or_default();
        let mut out = Vec::new();
        for frame in frames {
            if let Frame::ServerSentEvent(event) = frame {
                self.accept_event(event.data(), event.raw_bytes(), &mut out)?;
            }
        }
        Ok(self.stamp_responses_events(out))
    }

    /// Ends the upstream stream and emits terminal downstream events only
    /// when upstream actually completed a success generation.
    pub fn finish(&mut self) -> Result<Vec<Vec<u8>>, TranslateError> {
        if !self.streaming {
            return Ok(vec![chat_response_to_protocol_with_context(
                self.protocol,
                &self.nonstream_body,
                Some(&self.responses_context),
            )?]);
        }
        let frames = self
            .decoder
            .as_mut()
            .map(|decoder| decoder.finish())
            .unwrap_or_default();
        let mut out = Vec::new();
        for frame in frames {
            if let Frame::ServerSentEvent(event) = frame {
                self.accept_event(event.data(), event.raw_bytes(), &mut out)?;
            }
        }
        if self.finish_reason.is_some() {
            out.extend(self.terminal_events()?);
        }
        Ok(self.stamp_responses_events(out))
    }

    fn accept_event(
        &mut self,
        data: &[u8],
        raw: &[u8],
        out: &mut Vec<Vec<u8>>,
    ) -> Result<(), TranslateError> {
        if is_done(data) {
            if self.finish_reason.is_some() {
                out.extend(self.terminal_events()?);
            }
            return Ok(());
        }
        let Ok(chunk) = serde_json::from_slice::<Value>(data) else {
            // Comment-only keepalives carry no data and are harmless in both
            // downstream families; malformed partial frames never translate.
            if data.is_empty() && !raw.is_empty() {
                out.push(raw.to_vec());
            }
            return Ok(());
        };
        if chunk.get("error").is_some() {
            out.push(self.stream_error_event(&chunk, raw));
            return Ok(());
        }
        self.observe_chunk(&chunk, out)
    }

    fn stream_error_event(&self, chunk: &Value, raw: &[u8]) -> Vec<u8> {
        let Some(error) = chunk.get("error") else {
            return raw.to_vec();
        };
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("upstream stream error");
        let kind = error
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("api_error");
        match self.protocol {
            ProtocolFamily::AnthropicMessages => format!(
                "event: error\ndata: {}\n\n",
                serde_json::json!({
                    "type":"error",
                    "error":{"type":kind,"message":message},
                })
            )
            .into_bytes(),
            ProtocolFamily::OpenAiResponses => format!(
                "event: error\ndata: {}\n\n",
                serde_json::json!({
                    "type":"error",
                    "code":kind,
                    "message":message,
                    "param":null,
                })
            )
            .into_bytes(),
            ProtocolFamily::OpenAiChatCompletions => raw.to_vec(),
        }
    }

    fn stamp_responses_events(&mut self, events: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
        if self.protocol != ProtocolFamily::OpenAiResponses {
            return events;
        }
        events
            .into_iter()
            .map(|event| self.stamp_one_responses_event(event))
            .collect()
    }

    fn stamp_one_responses_event(&mut self, event: Vec<u8>) -> Vec<u8> {
        let Ok(text) = String::from_utf8(event.clone()) else {
            return event;
        };
        let mut data_json = None;
        for line in text.lines() {
            if let Some(data) = line.strip_prefix("data: ") {
                data_json = serde_json::from_str::<Value>(data).ok();
                break;
            }
        }
        let Some(mut data) = data_json else {
            return event;
        };
        if data.get("sequence_number").is_none() {
            data["sequence_number"] = Value::Number(self.responses_sequence.into());
        }
        self.responses_sequence += 1;
        let kind = text
            .lines()
            .find_map(|line| line.strip_prefix("event: "))
            .unwrap_or("")
            .to_owned();
        format!("event: {kind}\ndata: {}\n\n", data).into_bytes()
    }

    fn observe_chunk(
        &mut self,
        chunk: &Value,
        out: &mut Vec<Vec<u8>>,
    ) -> Result<(), TranslateError> {
        self.observe_metadata(chunk);
        self.ensure_started(out);
        self.observe_usage(chunk);
        let Some(choice) = chunk
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
        else {
            return self.finish_when_ready(out);
        };
        self.observe_delta(choice.get("delta"), out);
        if let Some(finish) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish_reason = Some(finish.to_owned());
        }
        self.finish_when_ready(out)
    }

    fn observe_metadata(&mut self, chunk: &Value) {
        if let Some(id) = chunk.get("id").and_then(Value::as_str) {
            self.id = id.to_owned();
        }
        if let Some(model) = chunk.get("model").and_then(Value::as_str) {
            self.model = model.to_owned();
        }
        if let Some(created) = chunk.get("created") {
            self.created = created.clone();
        }
    }

    fn observe_usage(&mut self, chunk: &Value) {
        if let Some(usage) = chunk.get("usage").filter(|u| u.is_object()) {
            self.usage = Some(usage.clone());
        }
    }

    fn observe_delta(&mut self, delta: Option<&Value>, out: &mut Vec<Vec<u8>>) {
        let Some(delta) = delta else {
            return;
        };
        if let Some(reasoning) = delta.get("reasoning_content").and_then(Value::as_str)
            && !reasoning.is_empty()
        {
            out.extend(self.reasoning_delta(reasoning));
        }
        if let Some(text) = delta.get("content").and_then(Value::as_str)
            && !text.is_empty()
        {
            self.text.push_str(text);
            out.extend(self.text_delta(text));
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                out.extend(self.tool_delta(call));
            }
        }
    }

    fn finish_when_ready(&mut self, out: &mut Vec<Vec<u8>>) -> Result<(), TranslateError> {
        if self.finish_reason.is_some() && self.usage.is_some() {
            out.extend(self.terminal_events()?);
        }
        Ok(())
    }

    fn ensure_started(&mut self, out: &mut Vec<Vec<u8>>) {
        if self.started {
            return;
        }
        self.started = true;
        match self.protocol {
            ProtocolFamily::AnthropicMessages => {
                out.push(crate::stream_anthropic::start(self));
            }
            ProtocolFamily::OpenAiResponses => {
                out.push(crate::stream_responses::start(self));
            }
            ProtocolFamily::OpenAiChatCompletions => {}
        }
    }

    fn reasoning_delta(&mut self, reasoning: &str) -> Vec<Vec<u8>> {
        match self.protocol {
            ProtocolFamily::AnthropicMessages => {
                crate::stream_anthropic::reasoning_delta(self, reasoning)
            }
            ProtocolFamily::OpenAiResponses => {
                crate::stream_responses::reasoning_delta(self, reasoning)
            }
            ProtocolFamily::OpenAiChatCompletions => Vec::new(),
        }
    }

    fn text_delta(&mut self, text: &str) -> Vec<Vec<u8>> {
        match self.protocol {
            ProtocolFamily::AnthropicMessages => crate::stream_anthropic::text_delta(self, text),
            ProtocolFamily::OpenAiResponses => crate::stream_responses::text_delta(self, text),
            ProtocolFamily::OpenAiChatCompletions => Vec::new(),
        }
    }

    fn tool_delta(&mut self, call: &Value) -> Vec<Vec<u8>> {
        let index = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        {
            let state = self.tools.entry(index).or_default();
            if let Some(id) = call.get("id").and_then(Value::as_str) {
                state.id = Some(id.to_owned());
            }
            if let Some(name) = call
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
            {
                state.name = Some(name.to_owned());
            }
            if let Some(arguments) = call
                .get("function")
                .and_then(|f| f.get("arguments"))
                .and_then(Value::as_str)
            {
                state.arguments.push_str(arguments);
            }
        }
        // Parallel Chat Completions tool calls may interleave argument
        // fragments by index. Anthropic blocks and Responses output items are
        // sequential, so fragments stay accumulated here and terminal emission
        // serializes each call in a valid lifecycle instead of reopening a
        // closed downstream item.
        let _ = index;
        Vec::new()
    }

    pub(crate) fn terminal_events(&mut self) -> Result<Vec<Vec<u8>>, TranslateError> {
        if self.terminal_sent {
            return Ok(Vec::new());
        }
        self.terminal_sent = true;
        match self.protocol {
            ProtocolFamily::AnthropicMessages => Ok(crate::stream_anthropic::terminal(self)),
            ProtocolFamily::OpenAiResponses => Ok(crate::stream_responses::terminal(self)),
            ProtocolFamily::OpenAiChatCompletions => Ok(Vec::new()),
        }
    }
}
