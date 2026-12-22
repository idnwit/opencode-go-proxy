use super::*;

#[test]
fn anthropic_request_reassembles_system_messages_and_tools() {
    let raw = r#"{
        "system": "You are helpful.",
        "messages": [
            {"role": "user", "content": "Hi"},
            {"role": "assistant", "content": [
                {"type": "text", "text": "Calling tool"},
                {"type": "tool_use", "id": "toolu_1", "name": "get_weather",
                 "input": {"city": "Hanoi"}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toalu_1", "content": "sunny"}
            ]}
        ]
    }"#;
    let blocks =
        request_blocks(ProtocolFamily::AnthropicMessages, raw).expect("case=anthropic request");
    assert_eq!(
        blocks,
        vec![
            text_block(TraceRole::System, "You are helpful.".to_owned()),
            text_block(TraceRole::User, "Hi".to_owned()),
            text_block(TraceRole::Assistant, "Calling tool".to_owned()),
            tool_call_block(
                TraceRole::Assistant,
                Some("get_weather".to_owned()),
                Some("toolu_1".to_owned()),
                Some("{\n  \"city\": \"Hanoi\"\n}".to_owned()),
            ),
            tool_result_block(Some("toalu_1".to_owned()), "sunny".to_owned()),
        ],
        "case=anthropic request blocks"
    );
}

#[test]
fn anthropic_sse_folds_tool_use_deltas_and_usage() {
    let raw = concat!(
        "event: message_start\n",
        r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10}}}"#,
        "\n\nevent: content_block_start\n",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"get_weather","input":{}}}"#,
        "\n\nevent: content_block_delta\n",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}}"#,
        "\n\nevent: content_block_delta\n",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"Hanoi\"}"}}"#,
        "\n\nevent: content_block_stop\n",
        r#"data: {"type":"content_block_stop","index":0}"#,
        "\n\nevent: message_delta\n",
        r#"data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":5,"cache_read_input_tokens":3}}"#,
        "\n\nevent: message_stop\n",
        r#"data: {"type":"message_stop"}"#,
        "\n"
    );
    let fold = response_fold(ProtocolFamily::AnthropicMessages, raw).expect("case=anthropic sse");
    assert_eq!(
        fold.blocks,
        vec![tool_call_block(
            TraceRole::Assistant,
            Some("get_weather".to_owned()),
            Some("toolu_1".to_owned()),
            Some("{\n  \"city\": \"Hanoi\"\n}".to_owned()),
        )],
        "case=anthropic sse folded tool call"
    );
    assert_eq!(
        fold.usage.stop_reason.as_deref(),
        Some("tool_use"),
        "case=anthropic sse stop_reason"
    );
    assert_eq!(
        fold.usage.output_tokens,
        Some(5),
        "case=anthropic sse output tokens"
    );
    assert_eq!(
        fold.usage.cache_read_tokens,
        Some(3),
        "case=anthropic sse cache read"
    );
    assert_eq!(fold.event_count, 7, "case=anthropic sse event count");
    assert_eq!(fold.error, None, "case=anthropic sse no error");
}

#[test]
fn chat_sse_folds_parallel_tool_calls_by_index() {
    let raw = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"a\",\"arguments\":\"{\\\"x\\\":\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_2\",\"function\":{\"name\":\"b\",\"arguments\":\"{\\\"y\\\":2} \"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"1}\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":9,\"prompt_tokens_details\":{\"cached_tokens\":2}}}\n\n",
        "data: [DONE]\n"
    );
    let fold = response_fold(ProtocolFamily::OpenAiChatCompletions, raw).expect("case=chat sse");
    assert_eq!(
        fold.blocks,
        vec![
            tool_call_block(
                TraceRole::Assistant,
                Some("a".to_owned()),
                Some("call_1".to_owned()),
                Some("{\n  \"x\": 1\n}".to_owned()),
            ),
            tool_call_block(
                TraceRole::Assistant,
                Some("b".to_owned()),
                Some("call_2".to_owned()),
                Some("{\n  \"y\": 2\n}".to_owned()),
            ),
        ],
        "case=chat sse parallel tool calls"
    );
    assert_eq!(
        fold.usage.stop_reason.as_deref(),
        Some("tool_calls"),
        "case=chat sse finish_reason"
    );
    assert_eq!(
        fold.usage.input_tokens,
        Some(7),
        "case=chat sse prompt tokens"
    );
    assert_eq!(
        fold.usage.cache_read_tokens,
        Some(2),
        "case=chat sse cached tokens"
    );
    assert_eq!(
        fold.event_count, 4,
        "case=chat sse event count excludes [DONE]"
    );
}

#[test]
fn responses_sse_folds_text_and_function_call_arguments() {
    let raw = concat!(
        "event: response.output_item.added\n",
        r#"data: {"type":"response.output_item.added","output_index":0,"item":{"type":"message"}}"#,
        "\n\nevent: response.output_text.delta\n",
        r#"data: {"type":"response.output_text.delta","output_index":0,"delta":"Hello "}"#,
        "\n\nevent: response.output_item.added\n",
        r#"data: {"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","call_id":"call_9","name":"lookup"}}"#,
        "\n\nevent: response.function_call_arguments.delta\n",
        r#"data: {"type":"response.function_call_arguments.delta","output_index":1,"delta":"{\"q\":"}"#,
        "\n\nevent: response.function_call_arguments.delta\n",
        r#"data: {"type":"response.function_call_arguments.delta","output_index":1,"delta":"\"x\"}"}"#,
        "\n\nevent: response.completed\n",
        r#"data: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":11,"output_tokens":4,"input_tokens_details":{"cached_tokens":1}}}}"#,
        "\n"
    );
    let fold = response_fold(ProtocolFamily::OpenAiResponses, raw).expect("case=responses sse");
    assert_eq!(
        fold.blocks,
        vec![
            text_block(TraceRole::Assistant, "Hello ".to_owned()),
            tool_call_block(
                TraceRole::Assistant,
                Some("lookup".to_owned()),
                Some("call_9".to_owned()),
                Some("{\n  \"q\": \"x\"\n}".to_owned()),
            ),
        ],
        "case=responses sse blocks"
    );
    assert_eq!(
        fold.usage.input_tokens,
        Some(11),
        "case=responses sse input tokens"
    );
    assert_eq!(
        fold.usage.output_tokens,
        Some(4),
        "case=responses sse output tokens"
    );
    assert_eq!(
        fold.usage.cache_read_tokens,
        Some(1),
        "case=responses sse cached tokens"
    );
    assert_eq!(
        fold.usage.stop_reason.as_deref(),
        Some("completed"),
        "case=responses sse status"
    );
}

#[test]
fn non_streaming_chat_json_response_folds_message() {
    let raw = r#"{
        "choices": [{"message": {"role": "assistant", "content": "Done"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 4, "prompt_tokens_details": {"cached_tokens": 1}}
    }"#;
    let fold = response_fold(ProtocolFamily::OpenAiChatCompletions, raw).expect("case=chat json");
    assert_eq!(
        fold.blocks,
        vec![text_block(TraceRole::Assistant, "Done".to_owned())],
        "case=chat json blocks"
    );
    assert_eq!(
        fold.usage.stop_reason.as_deref(),
        Some("stop"),
        "case=chat json finish_reason"
    );
    assert_eq!(
        fold.usage.input_tokens,
        Some(3),
        "case=chat json prompt tokens"
    );
    assert_eq!(
        fold.usage.output_tokens,
        Some(4),
        "case=chat json completion tokens"
    );
    assert_eq!(
        fold.usage.cache_read_tokens,
        Some(1),
        "case=chat json cached tokens"
    );
    assert_eq!(fold.event_count, 0, "case=chat json event count");
}

#[test]
fn chat_sse_preserves_text_tool_text_segment_order() {
    let raw = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{\\\"q\\\":\\\"x\\\"}\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n"
    );
    let fold =
        response_fold(ProtocolFamily::OpenAiChatCompletions, raw).expect("case=chat interleaved");
    assert_eq!(
        fold.blocks,
        vec![
            text_block(TraceRole::Assistant, "a".to_owned()),
            tool_call_block(
                TraceRole::Assistant,
                Some("lookup".to_owned()),
                Some("call_1".to_owned()),
                Some("{\n  \"q\": \"x\"\n}".to_owned()),
            ),
            text_block(TraceRole::Assistant, "b".to_owned()),
        ],
        "case=chat sse text/tool/text order"
    );
}

#[test]
fn chat_sse_reasoning_content_precedes_content() {
    let raw = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hard\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Done\"}}]}\n\n",
        "data: [DONE]\n"
    );
    let fold =
        response_fold(ProtocolFamily::OpenAiChatCompletions, raw).expect("case=chat reasoning sse");
    assert_eq!(
        fold.blocks,
        vec![
            thinking_block(TraceRole::Assistant, "think hard".to_owned()),
            text_block(TraceRole::Assistant, "Done".to_owned()),
        ],
        "case=chat sse reasoning first"
    );
}

#[test]
fn chat_request_assistant_reasoning_content_is_thinking_block() {
    let raw = r#"{"messages":[
        {"role":"user","content":"Hi"},
        {"role":"assistant","reasoning_content":"pondering","content":"Hello","tool_calls":[{"id":"call_1","function":{"name":"lookup","arguments":"{}"}}]}
    ]}"#;
    let blocks = request_blocks(ProtocolFamily::OpenAiChatCompletions, raw)
        .expect("case=chat request reasoning");
    assert_eq!(
        blocks,
        vec![
            text_block(TraceRole::User, "Hi".to_owned()),
            thinking_block(TraceRole::Assistant, "pondering".to_owned()),
            text_block(TraceRole::Assistant, "Hello".to_owned()),
            tool_call_block(
                TraceRole::Assistant,
                Some("lookup".to_owned()),
                Some("call_1".to_owned()),
                Some("{}".to_owned()),
            ),
        ],
        "case=chat request reasoning before content/tool"
    );
}

#[test]
fn non_streaming_chat_json_reasoning_content_precedes_tool_calls() {
    let raw = r#"{
        "choices": [{"message": {"role": "assistant", "reasoning_content": "thinking", "content": null, "tool_calls": [{"id": "call_1", "function": {"name": "lookup", "arguments": "{}"}}]}, "finish_reason": "tool_calls"}]
    }"#;
    let fold = response_fold(ProtocolFamily::OpenAiChatCompletions, raw)
        .expect("case=chat json reasoning");
    assert_eq!(
        fold.blocks,
        vec![
            thinking_block(TraceRole::Assistant, "thinking".to_owned()),
            tool_call_block(
                TraceRole::Assistant,
                Some("lookup".to_owned()),
                Some("call_1".to_owned()),
                Some("{}".to_owned()),
            ),
        ],
        "case=chat json reasoning then tool call"
    );
}

#[test]
fn error_payload_folds_to_error_with_empty_blocks() {
    let fold = response_fold(
        ProtocolFamily::AnthropicMessages,
        r#"{"type":"error","error":{"type":"invalid_request_error","message":"bad model"}}"#,
    )
    .expect("case=error payload");
    assert_eq!(
        fold.error.as_deref(),
        Some("bad model"),
        "case=error payload message"
    );
    assert!(fold.blocks.is_empty(), "case=error payload blocks empty");
    assert_eq!(fold.event_count, 0, "case=error payload event count");
}

#[test]
fn garbage_returns_none_for_both_functions() {
    for protocol in [
        ProtocolFamily::AnthropicMessages,
        ProtocolFamily::OpenAiChatCompletions,
        ProtocolFamily::OpenAiResponses,
    ] {
        assert_eq!(
            request_blocks(protocol, "not json at all"),
            None,
            "case=request garbage {protocol:?}"
        );
        assert_eq!(
            response_fold(protocol, "not json at all"),
            None,
            "case=response garbage {protocol:?}"
        );
        assert_eq!(
            request_blocks(protocol, ""),
            None,
            "case=request empty {protocol:?}"
        );
        assert_eq!(
            response_fold(protocol, ""),
            None,
            "case=response empty {protocol:?}"
        );
    }
    assert_eq!(
        request_blocks(ProtocolFamily::AnthropicMessages, r#"{"model":"x"}"#),
        None,
        "case=request without system or messages"
    );
}

#[test]
fn request_tools_extracts_all_three_protocols() {
    let anthropic = request_tools(
        ProtocolFamily::AnthropicMessages,
        r#"{"tools":[
            {"name":"Read","description":"Read a file","input_schema":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}},
            {"description":"unnamed","input_schema":{}}
        ]}"#,
    );
    assert_eq!(
        anthropic,
        vec![TraceToolDef {
            name: "Read".to_owned(),
            description: Some("Read a file".to_owned()),
            schema: Some(
                "{\n  \"properties\": {\n    \"path\": {\n      \"type\": \"string\"\n    }\n  },\n  \"required\": [\n    \"path\"\n  ],\n  \"type\": \"object\"\n}"
                    .to_owned(),
            ),
        }],
        "case=anthropic tools"
    );

    let chat = request_tools(
        ProtocolFamily::OpenAiChatCompletions,
        r#"{"tools":[
            {"type":"function","function":{"name":"search","description":"Search the web","parameters":{"type":"object","properties":{"q":{"type":"string"}}}}},
            {"type":"function","function":{"description":"unnamed"}}
        ]}"#,
    );
    assert_eq!(
        chat,
        vec![TraceToolDef {
            name: "search".to_owned(),
            description: Some("Search the web".to_owned()),
            schema: Some(
                "{\n  \"properties\": {\n    \"q\": {\n      \"type\": \"string\"\n    }\n  },\n  \"type\": \"object\"\n}"
                    .to_owned(),
            ),
        }],
        "case=chat tools"
    );

    let responses = request_tools(
        ProtocolFamily::OpenAiResponses,
        r#"{"tools":[
            {"type":"function","name":"lookup","description":"Look it up","parameters":{"type":"object"}},
            {"type":"web_search","name":"web"},
            {"name":"typeless","parameters":{"type":"object"}}
        ]}"#,
    );
    assert_eq!(
        responses,
        vec![
            TraceToolDef {
                name: "lookup".to_owned(),
                description: Some("Look it up".to_owned()),
                schema: Some("{\n  \"type\": \"object\"\n}".to_owned()),
            },
            TraceToolDef {
                name: "typeless".to_owned(),
                description: None,
                schema: Some("{\n  \"type\": \"object\"\n}".to_owned()),
            },
        ],
        "case=responses tools"
    );

    for protocol in [
        ProtocolFamily::AnthropicMessages,
        ProtocolFamily::OpenAiChatCompletions,
        ProtocolFamily::OpenAiResponses,
    ] {
        assert!(
            request_tools(protocol, "not json at all").is_empty(),
            "case=tools garbage {protocol:?}"
        );
        assert!(
            request_tools(protocol, r#"{"model":"x"}"#).is_empty(),
            "case=tools no tools key {protocol:?}"
        );
    }
}
