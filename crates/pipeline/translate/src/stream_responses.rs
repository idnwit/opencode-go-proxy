//! OpenAI Responses event emission for the chat-stream translator.

use serde_json::{Value, json};

use crate::response::{responses_stop_status, responses_usage};
use crate::stream::ChatStreamTranslator;

#[derive(Default)]
pub(crate) struct ResponsesStreamState {
    next_output_index: usize,
    active: Option<ActiveItem>,
    completed: Vec<Value>,
}

enum ActiveItem {
    Text {
        output_index: usize,
        item_id: String,
        text: String,
    },
    Reasoning {
        output_index: usize,
        item_id: String,
        text: String,
    },
}

pub(crate) fn start(translator: &ChatStreamTranslator) -> Vec<u8> {
    event(
        "response.created",
        json!({
            "type":"response.created",
            "response":{
                "id":translator.id,
                "object":"response",
                "created_at":translator.created,
                "model":translator.model,
                "status":"in_progress",
                "output":[],
                "parallel_tool_calls":translator.responses_context.parallel_tool_calls,
                "tool_choice":translator.responses_context.tool_choice,
                "tools":translator.responses_context.tools,
            }
        }),
    )
}

pub(crate) fn reasoning_delta(translator: &mut ChatStreamTranslator, delta: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if !matches!(
        translator.responses.active,
        Some(ActiveItem::Reasoning { .. })
    ) {
        out.extend(close_active(translator));
        let output_index = translator.responses.next_output_index;
        translator.responses.next_output_index += 1;
        let item_id = format!("rs_{}", output_index + 1);
        out.push(event(
            "response.output_item.added",
            json!({
                "type":"response.output_item.added",
                "output_index":output_index,
                "item":{
                    "id":item_id,
                    "type":"reasoning",
                    "status":"in_progress",
                    "summary":[],
                },
            }),
        ));
        out.push(event(
            "response.reasoning_summary_part.added",
            json!({
                "type":"response.reasoning_summary_part.added",
                "item_id":item_id,
                "output_index":output_index,
                "summary_index":0,
                "part":{"type":"summary_text","text":""},
            }),
        ));
        translator.responses.active = Some(ActiveItem::Reasoning {
            output_index,
            item_id,
            text: String::new(),
        });
    }
    if let Some(ActiveItem::Reasoning {
        output_index,
        item_id,
        text,
    }) = translator.responses.active.as_mut()
    {
        text.push_str(delta);
        out.push(event(
            "response.reasoning_summary_text.delta",
            json!({
                "type":"response.reasoning_summary_text.delta",
                "item_id":item_id,
                "output_index":output_index,
                "summary_index":0,
                "delta":delta,
                "logprobs":[],
            }),
        ));
    }
    out
}

pub(crate) fn text_delta(translator: &mut ChatStreamTranslator, delta: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if !matches!(translator.responses.active, Some(ActiveItem::Text { .. })) {
        out.extend(close_active(translator));
        let output_index = translator.responses.next_output_index;
        translator.responses.next_output_index += 1;
        let item_id = format!("item_{}", output_index + 1);
        out.push(event(
            "response.output_item.added",
            json!({
                "type":"response.output_item.added",
                "output_index":output_index,
                "item":{
                    "id":item_id,
                    "type":"message",
                    "status":"in_progress",
                    "role":"assistant",
                    "content":[],
                },
            }),
        ));
        out.push(event(
            "response.content_part.added",
            json!({
                "type":"response.content_part.added",
                "item_id":item_id,
                "output_index":output_index,
                "content_index":0,
                "part":{"type":"output_text","text":"","annotations":[]},
            }),
        ));
        translator.responses.active = Some(ActiveItem::Text {
            output_index,
            item_id,
            text: String::new(),
        });
    }
    if let Some(ActiveItem::Text {
        output_index,
        item_id,
        text,
    }) = translator.responses.active.as_mut()
    {
        text.push_str(delta);
        out.push(event(
            "response.output_text.delta",
            json!({
                "type":"response.output_text.delta",
                "item_id":item_id,
                "output_index":output_index,
                "content_index":0,
                "delta":delta,
                "logprobs":[],
            }),
        ));
    }
    out
}

pub(crate) fn terminal(translator: &mut ChatStreamTranslator) -> Vec<Vec<u8>> {
    let mut out = close_active(translator);
    out.extend(terminal_tool_events(translator));
    let status = responses_stop_status(translator.finish_reason.as_deref());
    let mut response = json!({
        "id":translator.id,
        "object":"response",
        "created_at":translator.created,
        "model":translator.model,
        "status":status,
        "output":translator.responses.completed,
        "parallel_tool_calls":translator.responses_context.parallel_tool_calls,
        "tool_choice":translator.responses_context.tool_choice,
        "tools":translator.responses_context.tools,
    });
    if status == "incomplete" {
        response["incomplete_details"] = json!({"reason":"max_output_tokens"});
    }
    if !translator.text.is_empty() {
        response["output_text"] = Value::String(translator.text.clone());
    }
    if let Some(usage) = translator.usage.as_ref() {
        response["usage"] = responses_usage(usage);
    }
    let terminal_kind = if status == "incomplete" {
        "response.incomplete"
    } else {
        "response.completed"
    };
    out.push(event(
        terminal_kind,
        json!({"type":terminal_kind,"response":response}),
    ));
    out
}

fn close_active(translator: &mut ChatStreamTranslator) -> Vec<Vec<u8>> {
    let Some(active) = translator.responses.active.take() else {
        return Vec::new();
    };
    match active {
        ActiveItem::Text {
            output_index,
            item_id,
            text,
        } => close_text(translator, output_index, item_id, text),
        ActiveItem::Reasoning {
            output_index,
            item_id,
            text,
        } => close_reasoning(translator, output_index, item_id, text),
    }
}

fn close_text(
    translator: &mut ChatStreamTranslator,
    output_index: usize,
    item_id: String,
    text: String,
) -> Vec<Vec<u8>> {
    let item = json!({
        "id":item_id,
        "type":"message",
        "status":"completed",
        "role":"assistant",
        "content":[{"type":"output_text","text":text,"annotations":[]}],
    });
    translator.responses.completed.push(item.clone());
    vec![
        event(
            "response.output_text.done",
            json!({"type":"response.output_text.done","item_id":item_id,"output_index":output_index,"content_index":0,"text":text,"logprobs":[]}),
        ),
        event(
            "response.content_part.done",
            json!({"type":"response.content_part.done","item_id":item_id,"output_index":output_index,"content_index":0,"part":{"type":"output_text","text":text,"annotations":[]}}),
        ),
        event(
            "response.output_item.done",
            json!({"type":"response.output_item.done","output_index":output_index,"item":item}),
        ),
    ]
}

fn close_reasoning(
    translator: &mut ChatStreamTranslator,
    output_index: usize,
    item_id: String,
    text: String,
) -> Vec<Vec<u8>> {
    let item = json!({
        "id":item_id,
        "type":"reasoning",
        "status":"completed",
        "summary":[{"type":"summary_text","text":text}],
    });
    translator.responses.completed.push(item.clone());
    vec![
        event(
            "response.reasoning_summary_text.done",
            json!({"type":"response.reasoning_summary_text.done","item_id":item_id,"output_index":output_index,"summary_index":0,"text":text}),
        ),
        event(
            "response.reasoning_summary_part.done",
            json!({"type":"response.reasoning_summary_part.done","item_id":item_id,"output_index":output_index,"summary_index":0,"part":{"type":"summary_text","text":text}}),
        ),
        event(
            "response.output_item.done",
            json!({"type":"response.output_item.done","output_index":output_index,"item":item}),
        ),
    ]
}

fn terminal_tool_events(translator: &mut ChatStreamTranslator) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let tools = std::mem::take(&mut translator.tools);
    for (tool_index, tool) in tools {
        let Some(name) = tool.name.clone() else {
            continue;
        };
        let output_index = translator.responses.next_output_index;
        translator.responses.next_output_index += 1;
        let item_id = format!("fc_{}", output_index + 1);
        let call_id = tool
            .id
            .clone()
            .unwrap_or_else(|| format!("call_{tool_index}"));
        let added_item =
            function_call_item(translator, &item_id, "in_progress", &call_id, &name, "");
        out.push(event(
            "response.output_item.added",
            json!({
                "type":"response.output_item.added",
                "output_index":output_index,
                "item":added_item,
            }),
        ));
        if !tool.arguments.is_empty() {
            out.push(event(
                "response.function_call_arguments.delta",
                json!({
                    "type":"response.function_call_arguments.delta",
                    "item_id":item_id,
                    "output_index":output_index,
                    "delta":tool.arguments,
                }),
            ));
        }
        let item = function_call_item(
            translator,
            &item_id,
            "completed",
            &call_id,
            &name,
            &tool.arguments,
        );
        translator.responses.completed.push(item.clone());
        out.push(event(
            "response.function_call_arguments.done",
            json!({"type":"response.function_call_arguments.done","item_id":item_id,"output_index":output_index,"arguments":tool.arguments}),
        ));
        out.push(event(
            "response.output_item.done",
            json!({"type":"response.output_item.done","output_index":output_index,"item":item}),
        ));
    }
    out
}

fn function_call_item(
    translator: &ChatStreamTranslator,
    item_id: &str,
    status: &str,
    call_id: &str,
    flat_name: &str,
    arguments: &str,
) -> Value {
    let (name, namespace) = translator
        .responses_context
        .namespace_tools
        .split_flattened(flat_name);
    let mut item = json!({
        "id":item_id,
        "type":"function_call",
        "status":status,
        "call_id":call_id,
        "name":name,
        "arguments":arguments,
    });
    if let Some(namespace) = namespace {
        item["namespace"] = Value::String(namespace);
    }
    item
}

fn event(kind: &str, data: Value) -> Vec<u8> {
    let data = serde_json::to_string(&data).unwrap_or_else(|_| "{}".to_owned());
    format!("event: {kind}\ndata: {data}\n\n").into_bytes()
}
