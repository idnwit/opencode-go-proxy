use ocp_pipeline_core::ProtocolFamily;
use serde_json::Value;

use crate::{
    ChatStreamTranslator, TranslateError, chat_response_to_protocol, request_to_chat_completions,
};

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("valid json")
}

fn data_events(output: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(output)
        .split("\n\n")
        .filter_map(|block| {
            block
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .map(|data| serde_json::from_str(data).expect("event json"))
        })
        .collect()
}

fn event_names(output: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(output)
        .split("\n\n")
        .filter_map(|block| {
            block
                .lines()
                .find_map(|line| line.strip_prefix("event: "))
                .map(str::to_owned)
        })
        .collect()
}

fn run_stream(protocol: ProtocolFamily, chunks: &[&str]) -> Vec<u8> {
    let mut translator = ChatStreamTranslator::new(protocol, true);
    let mut out = Vec::new();
    for chunk in chunks {
        out.extend(
            translator
                .accept(chunk.as_bytes())
                .expect("chunk translates")
                .into_iter()
                .flatten(),
        );
    }
    out.extend(
        translator
            .finish()
            .expect("finish translates")
            .into_iter()
            .flatten(),
    );
    out
}

#[test]
fn anthropic_request_maps_system_text_tools_and_results() {
    let body = br#"{
      "model":"claude-x","max_tokens":200,"system":"be terse","stream":true,"stream_options":{"include_usage":false},
      "messages":[
        {"role":"user","content":[{"type":"text","text":"what is up?"}]},
        {"role":"assistant","content":[
          {"type":"thinking","thinking":"need lookup","signature":"opaque"},{"type":"text","text":"checking"},{"type":"tool_use","id":"call-1","name":"lookup","input":{"q":"up"}}
        ]},
        {"role":"user","content":[{"type":"tool_result","tool_use_id":"call-1","content":"fine"}]}
      ],
      "tools":[{"name":"lookup","description":"look up","input_schema":{"type":"object"}}],
      "tool_choice":{"type":"tool","name":"lookup"}
    }"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::AnthropicMessages, body)
            .expect("request translates"),
    );
    assert_eq!(translated["messages"][0]["role"], "system");
    assert_eq!(translated["messages"][1]["role"], "user");
    assert_eq!(
        translated["messages"][2]["tool_calls"][0]["function"]["arguments"],
        r#"{"q":"up"}"#
    );
    assert_eq!(
        translated["messages"][2]["reasoning_content"],
        "need lookup"
    );
    assert_eq!(translated["messages"][3]["role"], "tool");
    assert_eq!(translated["messages"][3]["tool_call_id"], "call-1");
    assert_eq!(translated["tools"][0]["function"]["name"], "lookup");
    assert_eq!(translated["tool_choice"]["function"]["name"], "lookup");
    assert_eq!(translated["stream_options"]["include_usage"], true);
}

#[test]
fn anthropic_enabled_thinking_maps_to_local_reasoning_effort() {
    let body = br#"{"model":"m","max_tokens":100,"thinking":{"type":"enabled","budget_tokens":2048},"messages":[{"role":"user","content":"hi"}]}"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::AnthropicMessages, body).expect("translates"),
    );
    assert_eq!(translated["reasoning_effort"], "high");

    let disabled = br#"{"model":"m","max_tokens":100,"thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#;
    assert_eq!(
        request_to_chat_completions(ProtocolFamily::AnthropicMessages, disabled),
        Err(TranslateError::UnsupportedCapability)
    );

    // Current Claude Code sends adaptive thinking by default.
    let adaptive = br#"{"model":"m","max_tokens":100,"thinking":{"type":"adaptive","display":"omitted"},"messages":[{"role":"user","content":"hi"}]}"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::AnthropicMessages, adaptive)
            .expect("translates"),
    );
    assert_eq!(translated["reasoning_effort"], "high");
}

#[test]
fn anthropic_stop_sequences_map_to_chat_stop() {
    let body = br#"{"model":"m","max_tokens":100,"stop_sequences":["</block>","end"],"messages":[{"role":"user","content":"hi"}]}"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::AnthropicMessages, body).expect("translates"),
    );
    assert_eq!(translated["stop"][0], "</block>");
    assert_eq!(translated["stop"][1], "end");
    assert!(translated.get("stop_sequences").is_none());

    let null = br#"{"model":"m","max_tokens":100,"stop_sequences":null,"messages":[{"role":"user","content":"hi"}]}"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::AnthropicMessages, null).expect("translates"),
    );
    assert!(translated.get("stop").is_none());
}

#[test]
fn malformed_stop_shapes_are_invalid_requests() {
    let cases: Vec<(ProtocolFamily, &[u8])> = vec![
        (
            ProtocolFamily::AnthropicMessages,
            br#"{"model":"m","max_tokens":1,"stop_sequences":"end","messages":[{"role":"user","content":"hi"}]}"#,
        ),
        (
            ProtocolFamily::AnthropicMessages,
            br#"{"model":"m","max_tokens":1,"stop_sequences":["end",1],"messages":[{"role":"user","content":"hi"}]}"#,
        ),
        (
            ProtocolFamily::OpenAiResponses,
            br#"{"model":"m","input":"hi","stop":{"sequence":"end"}}"#,
        ),
        (
            ProtocolFamily::OpenAiResponses,
            br#"{"model":"m","input":"hi","stop":["end",1]}"#,
        ),
    ];
    for (protocol, body) in cases {
        assert_eq!(
            request_to_chat_completions(protocol, body),
            Err(TranslateError::InvalidRequest),
            "case={protocol:?} rejects malformed stop shape"
        );
    }
}

#[test]
fn responses_stop_copies_to_chat_stop() {
    let string = br#"{"model":"m","input":"hi","stop":"end"}"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::OpenAiResponses, string).expect("translates"),
    );
    assert_eq!(translated["stop"], "end");

    let array = br#"{"model":"m","input":"hi","stop":["</block>","end"]}"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::OpenAiResponses, array).expect("translates"),
    );
    assert_eq!(translated["stop"][0], "</block>");
    assert_eq!(translated["stop"][1], "end");

    let null = br#"{"model":"m","input":"hi","stop":null}"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::OpenAiResponses, null).expect("translates"),
    );
    assert!(translated.get("stop").is_none());
}

#[test]
fn responses_developer_role_maps_to_chat_system() {
    let body = br#"{
      "model":"gpt-x",
      "input":[
        {"type":"message","role":"developer","content":[{"type":"input_text","text":"be precise"}]},
        {"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]}
      ]
    }"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::OpenAiResponses, body).expect("translates"),
    );
    assert_eq!(translated["messages"][0]["role"], "system");
    assert_eq!(
        translated["messages"][0]["content"][0]["text"],
        "be precise"
    );
    assert_eq!(translated["messages"][1]["role"], "user");
}

#[test]
fn anthropic_output_effort_maps_supported_levels_and_rejects_stronger() {
    let body = br#"{"model":"m","max_tokens":100,"output_config":{"effort":"low"},"messages":[{"role":"user","content":"hi"}]}"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::AnthropicMessages, body).expect("translates"),
    );
    assert_eq!(translated["reasoning_effort"], "low");

    let xhigh = br#"{"model":"m","max_tokens":100,"output_config":{"effort":"xhigh"},"messages":[{"role":"user","content":"hi"}]}"#;
    assert_eq!(
        request_to_chat_completions(ProtocolFamily::AnthropicMessages, xhigh),
        Err(TranslateError::UnsupportedCapability)
    );
}

#[test]
fn responses_namespace_tools_flatten_upstream_and_restore_downstream() {
    let request = br#"{
      "model":"gpt-x",
      "input":[
        {"type":"function_call","call_id":"call-1","namespace":"crm","name":"get_customer","arguments":"{\"id\":1}"}
      ],
      "tools":[
        {"type":"function","name":"crm__get_customer","description":"direct collision","parameters":{"type":"object"}},
        {"type":"namespace","name":"crm","description":"CRM tools","tools":[
          {"type":"function","name":"get_customer","description":"Fetch customer","parameters":{"type":"object"}}
        ]}
      ],
      "tool_choice":{"type":"function","namespace":"crm","name":"get_customer"}
    }"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::OpenAiResponses, request)
            .expect("namespace request translates"),
    );
    let names = translated["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["function"]["name"].as_str().expect("name"))
        .collect::<Vec<_>>();
    assert_eq!(names, ["crm__get_customer", "crm__get_customer__1"]);
    assert_eq!(
        translated["tools"][1]["function"]["description"],
        "CRM tools\n\nFetch customer"
    );
    assert_eq!(
        translated["messages"][0]["tool_calls"][0]["function"]["name"],
        "crm__get_customer__1"
    );
    assert_eq!(
        translated["tool_choice"]["function"]["name"],
        "crm__get_customer__1"
    );

    let chunks = [
        "data: {\"id\":\"c\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-2\",\"function\":{\"name\":\"crm__get_customer__1\",\"arguments\":\"{\\\"id\\\":2}\"}}]},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\ndata: [DONE]\n\n",
    ];
    let mut translator =
        ChatStreamTranslator::new(ProtocolFamily::OpenAiResponses, true).with_request_body(request);
    let mut streamed = Vec::new();
    for chunk in translator.accept(chunks[0].as_bytes()).expect("stream") {
        streamed.extend(chunk);
    }
    for chunk in translator.finish().expect("finish") {
        streamed.extend(chunk);
    }
    let events = data_events(&streamed);
    let function_done = events
        .iter()
        .find(|event| {
            event["type"] == "response.output_item.done" && event["item"]["type"] == "function_call"
        })
        .expect("function done");
    assert_eq!(function_done["item"]["namespace"], "crm");
    assert_eq!(function_done["item"]["name"], "get_customer");
    assert!(
        !function_done["item"]["name"]
            .as_str()
            .unwrap()
            .contains("__1")
    );
    let terminal = events.last().expect("terminal");
    assert_eq!(terminal["response"]["output"][0]["namespace"], "crm");
    assert_eq!(terminal["response"]["output"][0]["name"], "get_customer");

    let nonstream_body = br#"{"id":"chatcmpl-1","object":"chat.completion","created":1,"model":"m","choices":[{"index":0,"message":{"role":"assistant","tool_calls":[{"id":"call-3","type":"function","function":{"name":"crm__get_customer__1","arguments":"{\"id\":3}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#;
    let mut nonstream = ChatStreamTranslator::new(ProtocolFamily::OpenAiResponses, false)
        .with_request_body(request);
    assert!(nonstream.accept(nonstream_body).expect("accept").is_empty());
    let converted = nonstream.finish().expect("finish").concat();
    let converted = json(&converted);
    assert_eq!(converted["output"][0]["namespace"], "crm");
    assert_eq!(converted["output"][0]["name"], "get_customer");
}

#[test]
fn unsupported_required_semantics_reject_instead_of_being_dropped() {
    let cases: Vec<(ProtocolFamily, &[u8])> = vec![
        (
            ProtocolFamily::AnthropicMessages,
            br#"{"model":"m","max_tokens":1,"messages":[{"role":"user","content":"hi"}],"tools":[{"type":"web_search_20250305","name":"web_search"}]}"#,
        ),
        (
            ProtocolFamily::OpenAiResponses,
            br#"{"model":"m","input":"hi","previous_response_id":"resp_1"}"#,
        ),
        (
            ProtocolFamily::OpenAiResponses,
            br#"{"model":"m","input":"hi","tools":[{"type":"web_search"}]}"#,
        ),
        (
            ProtocolFamily::OpenAiResponses,
            br#"{"model":"m","input":[{"type":"message","role":"user","content":[{"type":"input_image","image_url":"https://example.test/a.png"}]}]}"#,
        ),
        (
            ProtocolFamily::OpenAiResponses,
            br#"{"model":"m","input":"hi","modalities":["text","audio"]}"#,
        ),
    ];
    for (protocol, body) in cases {
        assert_eq!(
            request_to_chat_completions(protocol, body),
            Err(TranslateError::UnsupportedCapability),
            "case={protocol:?} rejects unsupported semantics"
        );
    }
}

#[test]
fn responses_reasoning_item_attaches_to_following_assistant_message() {
    let body = br#"{
      "model":"gpt-x",
      "input":[
        {"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]},
        {"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"think"}]},
        {"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer"}]}
      ]
    }"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::OpenAiResponses, body)
            .expect("request translates"),
    );
    assert_eq!(translated["messages"][1]["role"], "assistant");
    assert_eq!(translated["messages"][1]["reasoning_content"], "think");
    assert_eq!(translated["messages"][1]["content"][0]["text"], "answer");
}

#[test]
fn responses_request_maps_instructions_input_parts_and_function_output() {
    let body = br#"{
      "model":"gpt-x","instructions":"be terse","max_output_tokens":100,"stream":true,
      "input":[
        {"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]},
        {"type":"function_call","call_id":"call-1","name":"lookup","arguments":"{\"q\":1}"},
        {"type":"function_call_output","call_id":"call-1","output":"done"}
      ],
      "tools":[{"type":"function","name":"lookup","description":"look","parameters":{"type":"object"}}],
      "reasoning":{"effort":"low"}
    }"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::OpenAiResponses, body)
            .expect("request translates"),
    );
    assert_eq!(translated["messages"][0]["content"], "be terse");
    assert_eq!(translated["messages"][1]["role"], "user");
    assert_eq!(translated["messages"][2]["tool_calls"][0]["id"], "call-1");
    assert_eq!(translated["messages"][3]["role"], "tool");
    assert_eq!(translated["max_tokens"], 100);
    assert_eq!(translated["reasoning_effort"], "low");
    assert_eq!(translated["tools"][0]["function"]["name"], "lookup");
}

fn chat_sse_with_usage() -> Vec<&'static str> {
    vec![
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":123,\"model\":\"local-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}],\"usage\":null}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":123,\"model\":\"local-model\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hel\"},\"finish_reason\":null}],\"usage\":null}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":123,\"model\":\"local-model\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}],\"usage\":null}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":123,\"model\":\"local-model\",\"choices\":[],\"usage\":{\"prompt_tokens\":42,\"completion_tokens\":7,\"total_tokens\":49,\"prompt_tokens_details\":{\"cached_tokens\":10},\"completion_tokens_details\":{\"reasoning_tokens\":3}}}\n\ndata: [DONE]\n\n",
    ]
}

#[test]
fn anthropic_stream_orders_lifecycle_and_terminal_usage() {
    let output = run_stream(ProtocolFamily::AnthropicMessages, &chat_sse_with_usage());
    let names = event_names(&output);
    assert_eq!(
        names,
        vec![
            "message_start",
            "content_block_start",
            "content_block_delta",
            "content_block_delta",
            "content_block_stop",
            "message_delta",
            "message_stop"
        ]
    );
    assert!(!String::from_utf8_lossy(&output).contains("[DONE]"));
    let events = data_events(&output);
    assert_eq!(events[1]["index"], 0);
    assert_eq!(events[2]["delta"]["text"], "hel");
    assert_eq!(events[3]["delta"]["text"], "lo");
    assert_eq!(events[5]["delta"]["stop_reason"], "end_turn");
    assert!(events[5]["delta"]["stop_sequence"].is_null());
    let usage = &events[5]["usage"];
    assert_eq!(usage["input_tokens"], 32);
    assert_eq!(usage["cache_read_input_tokens"], 10);
    assert_eq!(usage["output_tokens"], 7);
}

#[test]
fn responses_stream_orders_text_lifecycle_and_usage() {
    let output = run_stream(ProtocolFamily::OpenAiResponses, &chat_sse_with_usage());
    let names = event_names(&output);
    assert_eq!(
        names,
        vec![
            "response.created",
            "response.output_item.added",
            "response.content_part.added",
            "response.output_text.delta",
            "response.output_text.delta",
            "response.output_text.done",
            "response.content_part.done",
            "response.output_item.done",
            "response.completed"
        ]
    );
    let events = data_events(&output);
    assert_eq!(events[3]["delta"], "hel");
    assert_eq!(events[3]["logprobs"], serde_json::json!([]));
    assert_eq!(events[4]["delta"], "lo");
    assert_eq!(events[2]["part"]["annotations"], serde_json::json!([]));
    assert_eq!(events[0]["sequence_number"], 0);
    assert_eq!(events[8]["sequence_number"], 8);
    let usage = &events[8]["response"]["usage"];
    assert_eq!(usage["input_tokens"], 42);
    assert_eq!(usage["input_tokens_details"]["cached_tokens"], 10);
    assert_eq!(usage["output_tokens_details"]["reasoning_tokens"], 3);
    assert_eq!(usage["input_tokens_details"]["cache_write_tokens"], 0);
}

#[test]
fn responses_stream_preserves_tool_argument_fragment_order() {
    let chunks = vec![
        "data: {\"id\":\"c\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-1\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{\\\"q\\\":\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"up\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c\",\"created\":1,\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"id\":\"c\",\"created\":1,\"model\":\"m\",\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\ndata: [DONE]\n\n",
    ];
    let output = run_stream(ProtocolFamily::OpenAiResponses, &chunks);
    let names = event_names(&output);
    let add = names
        .iter()
        .position(|n| n == "response.output_item.added")
        .unwrap();
    let delta = names
        .iter()
        .position(|n| n == "response.function_call_arguments.delta")
        .unwrap();
    assert!(add < delta, "function item starts before argument deltas");
    let events = data_events(&output);
    let completed = events.last().expect("completed");
    assert_eq!(
        completed["response"]["output"][0]["arguments"],
        r#"{"q":"up"}"#
    );
}

#[test]
fn non_streaming_response_converts_tool_calls_and_usage() {
    let body = br#"{"id":"chatcmpl-1","object":"chat.completion","created":1,"model":"m","choices":[{"index":0,"message":{"role":"assistant","content":"hello","reasoning_content":"thinking","tool_calls":[{"id":"call-1","type":"function","function":{"name":"lookup","arguments":"{\"q\":1}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":42,"completion_tokens":7,"total_tokens":49,"prompt_tokens_details":{"cached_tokens":10}}}"#;
    let anthropic = json(
        &chat_response_to_protocol(ProtocolFamily::AnthropicMessages, body)
            .expect("anthropic converts"),
    );
    assert_eq!(anthropic["type"], "message");
    assert_eq!(anthropic["content"][0]["type"], "thinking");
    assert_eq!(anthropic["content"][0]["thinking"], "thinking");
    assert_eq!(anthropic["content"][1]["type"], "text");
    assert_eq!(anthropic["content"][2]["type"], "tool_use");
    assert_eq!(anthropic["content"][2]["input"]["q"], 1);
    assert_eq!(anthropic["stop_reason"], "tool_use");
    assert_eq!(anthropic["usage"]["input_tokens"], 32);

    let responses = json(
        &chat_response_to_protocol(ProtocolFamily::OpenAiResponses, body)
            .expect("responses converts"),
    );
    assert_eq!(responses["object"], "response");
    assert_eq!(responses["output"][0]["type"], "reasoning");
    assert_eq!(responses["output"][0]["summary"][0]["text"], "thinking");
    assert_eq!(responses["output"][2]["type"], "function_call");
    assert_eq!(responses["output"][2]["arguments"], r#"{"q":1}"#);
    assert_eq!(responses["usage"]["input_tokens"], 42);
    assert!(responses.get("parallel_tool_calls").is_some());
    assert!(responses.get("tool_choice").is_some());
    assert!(responses.get("tools").is_some());
}

#[test]
fn non_streaming_anthropic_stop_finish_never_fabricates_stop_sequence_metadata() {
    let body = br#"{"id":"chatcmpl-1","object":"chat.completion","created":1,"model":"m","choices":[{"index":0,"message":{"role":"assistant","content":"alpha"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#;
    let anthropic = json(
        &chat_response_to_protocol(ProtocolFamily::AnthropicMessages, body)
            .expect("anthropic converts"),
    );
    assert_eq!(anthropic["stop_reason"], "end_turn");
    assert!(anthropic["stop_sequence"].is_null());
}

#[test]
fn reasoning_streams_to_protocol_native_thinking_or_reasoning_items() {
    let chunks = vec![
        r#"data: {"id":"c","created":1,"model":"m","choices":[{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]}

"#,
        r#"data: {"id":"c","created":1,"model":"m","choices":[{"index":0,"delta":{"reasoning_content":"think"},"finish_reason":null}]}

"#,
        r#"data: {"id":"c","created":1,"model":"m","choices":[{"index":0,"delta":{"content":"answer"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}

data: [DONE]

"#,
    ];
    let anthropic = run_stream(ProtocolFamily::AnthropicMessages, &chunks);
    let names = event_names(&anthropic);
    assert!(names.contains(&"content_block_start".to_owned()));
    let text = String::from_utf8_lossy(&anthropic);
    assert!(text.contains("thinking_delta"));
    assert!(text.contains("signature_delta"));
    assert!(text.contains("text_delta"));

    let responses = run_stream(ProtocolFamily::OpenAiResponses, &chunks);
    let text = String::from_utf8_lossy(&responses);
    assert!(text.contains("response.reasoning_summary_part.added"));
    assert!(text.contains("response.reasoning_summary_text.delta"));
    assert!(text.contains("response.reasoning_summary_text.done"));
    assert!(text.contains("response.output_text.delta"));
}

#[test]
fn interleaved_parallel_tool_fragments_serialize_as_valid_sequential_items() {
    let chunks = vec![
        r#"data: {"id":"c","created":1,"model":"m","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"call-a","function":{"name":"one","arguments":"{\"a\":"}},{"index":1,"id":"call-b","function":{"name":"two","arguments":"{\"b\":"}}]},"finish_reason":null}]}

"#,
        r#"data: {"id":"c","created":1,"model":"m","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}},{"index":1,"function":{"arguments":"2}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}

data: [DONE]

"#,
    ];
    let anthropic =
        String::from_utf8_lossy(&run_stream(ProtocolFamily::AnthropicMessages, &chunks))
            .into_owned();
    let first_stop = anthropic.find("content_block_stop").expect("first stop");
    let second_start = anthropic
        .find(r#""name":"two""#)
        .expect("second tool starts");
    assert!(
        first_stop < second_start,
        "case=no reopened anthropic block"
    );
    assert!(anthropic.contains(r#""partial_json":"{\"a\":1}""#));
    assert!(anthropic.contains(r#""partial_json":"{\"b\":2}""#));

    let responses =
        String::from_utf8_lossy(&run_stream(ProtocolFamily::OpenAiResponses, &chunks)).into_owned();
    assert!(responses.contains(r#""arguments":"{\"a\":1}""#));
    assert!(responses.contains(r#""arguments":"{\"b\":2}""#));
}

#[test]
fn responses_length_finish_uses_incomplete_terminal_event() {
    let chunks = vec![
        r#"data: {"id":"c","created":1,"model":"m","choices":[{"index":0,"delta":{"role":"assistant","content":"cut"},"finish_reason":"length"}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}

"#,
        "data: [DONE]

",
    ];
    let output = run_stream(ProtocolFamily::OpenAiResponses, &chunks);
    let events = data_events(&output);
    let terminal = events.last().expect("terminal");
    assert_eq!(terminal["type"], "response.incomplete");
    assert_eq!(terminal["response"]["status"], "incomplete");
    assert_eq!(
        terminal["response"]["incomplete_details"]["reason"],
        "max_output_tokens"
    );
}

#[test]
fn responses_terminal_echoes_strict_client_configuration_fields() {
    let request = br#"{"model":"m","stream":true,"input":"hi","parallel_tool_calls":false,"tool_choice":"required","tools":[{"type":"function","name":"lookup","description":"lookup","parameters":{"type":"object"}}]}"#;
    let mut translator = crate::ChatStreamTranslator::new(ProtocolFamily::OpenAiResponses, true)
        .with_request_body(request);
    let out = translator
        .accept(
            br#"data: {"id":"c","created":1,"model":"m","choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}

data: [DONE]

"#,
        )
        .expect("chunks translate");
    let text = out
        .iter()
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect::<String>();
    assert!(text.contains(r#""parallel_tool_calls":false"#));
    assert!(text.contains(r#""tool_choice":"required""#));
    assert!(text.contains(r#""name":"lookup""#));
}

#[test]
fn midstream_errors_convert_to_downstream_error_events() {
    let chunks = vec![
        r#"data: {"id":"c","created":1,"model":"m","choices":[{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]}

"#,
        r#"data: {"error":{"message":"worker ended","type":"api_error"}}

"#,
    ];
    let anthropic =
        String::from_utf8_lossy(&run_stream(ProtocolFamily::AnthropicMessages, &chunks))
            .into_owned();
    assert!(anthropic.contains("event: error"));
    assert!(anthropic.contains(r#""type":"error""#));
    assert!(anthropic.contains(r#""message":"worker ended""#));

    let responses =
        String::from_utf8_lossy(&run_stream(ProtocolFamily::OpenAiResponses, &chunks)).into_owned();
    assert!(responses.contains("event: error"));
    assert!(responses.contains(r#""code":"api_error""#));
    assert!(responses.contains(r#""sequence_number":1"#));
}

#[test]
fn split_and_malformed_frames_never_panic_or_invent_completion() {
    let mut translator = ChatStreamTranslator::new(ProtocolFamily::AnthropicMessages, true);
    assert!(
        translator
            .accept(b"data: {broken")
            .expect("accept")
            .is_empty()
    );
    assert!(translator.finish().expect("finish").is_empty());
}

fn anthropic_user_blocks(blocks: &str) -> Result<Vec<u8>, TranslateError> {
    let body = format!(
        r#"{{"model":"m","max_tokens":1,"messages":[{{"role":"user","content":[{{"type":"text","text":"hi"}},{blocks}]}}]}}"#
    );
    request_to_chat_completions(ProtocolFamily::AnthropicMessages, body.as_bytes())
}

#[test]
fn anthropic_unmappable_content_rejects_instead_of_being_dropped() {
    for block in [
        r#"{"type":"image","source":{"type":"url","url":"https://example.test/a.png"}}"#,
        r#"{"type":"image","source":{"type":"file","file_id":"file_1"}}"#,
        r#"{"type":"document","source":{"type":"text","media_type":"text/plain","data":"x"}}"#,
        r#"{"type":"document","source":{"type":"url","url":"https://example.test/a.pdf"}}"#,
        r#"{"type":"audio","source":{"type":"base64","media_type":"audio/wav","data":"AA=="}}"#,
        r#"{"type":"input_audio","input_audio":{"data":"AA==","format":"wav"}}"#,
    ] {
        assert_eq!(
            anthropic_user_blocks(block),
            Err(TranslateError::UnsupportedCapability),
            "case={block}"
        );
    }
}

#[test]
fn anthropic_inline_images_map_to_data_urls() {
    for block in [
        r#"{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AA=="}}"#,
        r#"{"type":"image","source":{"type":"url","url":"data:image/png;base64,AA=="}}"#,
    ] {
        let translated = json(&anthropic_user_blocks(block).expect("inline image translates"));
        assert_eq!(
            translated["messages"][0]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AA==",
            "case={block}"
        );
    }
}

#[test]
fn anthropic_ancillary_blocks_are_omitted_not_rejected() {
    let body = br#"{"model":"m","max_tokens":1,"messages":[
      {"role":"assistant","content":[
        {"type":"thinking","thinking":"plan","signature":"sig"},
        {"type":"redacted_thinking","data":"opaque"},
        {"type":"server_tool_use","id":"st_1","name":"web_search","input":{}},
        {"type":"web_search_tool_result","tool_use_id":"st_1","content":[]},
        {"type":"text","text":"done","cache_control":{"type":"ephemeral"},"citations":[{"type":"char_location"}]}
      ]}]}"#;
    let translated = json(
        &request_to_chat_completions(ProtocolFamily::AnthropicMessages, body).expect("translates"),
    );
    assert_eq!(
        translated["messages"],
        serde_json::json!([{
            "role":"assistant",
            "content":[{"type":"text","text":"done"}],
            "reasoning_content":"plan",
        }])
    );
}
