use crate::engine::InferenceEngine;
use crate::types::{ChatChunk, ChatRequest, TokenStream, ToolCall};
use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures::StreamExt;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use starship_core::CoreError;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct AnthropicClient {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model_id: String,
    http: reqwest::Client,
}

impl AnthropicClient {
    #[must_use]
    pub fn new(
        base_url: impl Into<String>,
        api_key: Option<String>,
        model_id: impl Into<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            api_key,
            model_id: model_id.into(),
            http: reqwest::Client::new(),
        }
    }
}

#[derive(Serialize)]
struct AnthropicPayload<'a> {
    model: &'a str,
    messages: Vec<serde_json::Value>,
    max_tokens: u32,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<serde_json::Value>,
}

fn wire_messages(req: &ChatRequest) -> Vec<serde_json::Value> {
    use crate::types::Role;
    use serde_json::json;
    let mut out = Vec::new();
    let mut pending = std::collections::HashSet::new();
    for m in &req.messages {
        match m.role {
            Role::System => {}
            Role::User => out.push(json!({"role":"user","content":m.content})),
            Role::Assistant => {
                let mut blocks = Vec::new();
                if !m.content.is_empty() {
                    blocks.push(json!({"type":"text","text":m.content}));
                }
                for call in m.tool_calls.iter().flatten() {
                    pending.insert(call.id.as_str());
                    blocks.push(json!({"type":"tool_use","id":call.id,"name":call.name,"input":call.arguments}));
                }
                if !blocks.is_empty() {
                    out.push(json!({"role":"assistant","content":blocks}));
                }
            }
            Role::Tool => {
                if let Some(id) = m.tool_call_id.as_deref().filter(|id| pending.remove(id)) {
                    out.push(json!({"role":"user","content":[{"type":"tool_result","tool_use_id":id,"content":m.content}]}));
                }
            }
        }
    }
    out
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum AnthropicEvent {
    #[serde(rename = "content_block_start")]
    ContentBlockStart {
        index: usize,
        content_block: AnthropicContentBlock,
    },
    #[serde(rename = "content_block_delta")]
    ContentBlockDelta { index: usize, delta: AnthropicDelta },
    #[serde(rename = "message_delta")]
    MessageDelta { delta: AnthropicMessageDelta },
    #[serde(rename = "message_stop")]
    MessageStop,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum AnthropicDelta {
    #[serde(rename = "input_json_delta")]
    InputJsonDelta { partial_json: String },
    #[serde(rename = "text_delta")]
    TextDelta { text: String },
    #[serde(rename = "thinking_delta")]
    ThinkingDelta { thinking: String },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct AnthropicMessageDelta {
    stop_reason: Option<String>,
}

#[derive(Deserialize)]
struct AnthropicContentBlock {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    name: Option<String>,
}

/// index -> (id, name, accumulated arguments JSON string)
type PendingCalls = BTreeMap<usize, (String, String, String)>;

fn drain_tool_calls(pending: &Mutex<PendingCalls>) -> Option<Vec<ToolCall>> {
    let mut calls = pending.lock().ok()?;
    if calls.is_empty() {
        return None;
    }
    Some(
        std::mem::take(&mut *calls)
            .into_values()
            .map(|(id, name, arguments)| ToolCall {
                id,
                name,
                arguments: if arguments.is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::from_str(&arguments).unwrap_or(serde_json::Value::Null)
                },
            })
            .collect(),
    )
}

#[async_trait]
impl InferenceEngine for AnthropicClient {
    async fn stream_chat(&self, req: ChatRequest) -> Result<TokenStream, CoreError> {
        let url = format!("{}/messages", self.base_url.trim_end_matches('/'));

        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));

        if let Some(ref key) = self.api_key
            && let Ok(val) = HeaderValue::from_str(key)
        {
            headers.insert("x-api-key", val);
        }

        let system_text = req.system_prompt.as_deref().or_else(|| {
            req.messages
                .iter()
                .find(|m| m.role == crate::types::Role::System)
                .map(|m| m.content.as_str())
        });
        let messages = wire_messages(&req);
        let budget = match req.reasoning_effort.as_deref() {
            Some("low") => Some(1024_u32),
            Some("medium") => Some(4096_u32),
            Some("high") => Some(8192_u32),
            _ => None,
        };
        let requested_max = req.max_tokens.unwrap_or(4096);
        let max_tokens = budget.map_or(requested_max, |b| requested_max.max(b + 1024));
        let payload = AnthropicPayload {
            model: &self.model_id,
            messages,
            max_tokens,
            stream: true,
            system: system_text,
            tools: req
                .tools
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "name":t.name,"description":t.description,"input_schema":t.parameters
                    })
                })
                .collect(),
            thinking: budget.map(|b| serde_json::json!({ "type": "enabled", "budget_tokens": b })),
        };

        let response = self
            .http
            .post(&url)
            .headers(headers)
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                CoreError::infer(
                    "infer.cloud_endpoint_unreachable",
                    true,
                    format!("Failed to reach Anthropic endpoint at {url}: {e}"),
                    None,
                )
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(CoreError::infer(
                "infer.cloud_auth_failed",
                status.as_u16() == 429 || status.is_server_error(),
                format!("Anthropic API error ({status}): {text}"),
                Some(serde_json::json!({ "status": status.as_u16() })),
            ));
        }

        let event_stream = response.bytes_stream().eventsource();
        let pending: Arc<Mutex<PendingCalls>> = Arc::new(Mutex::new(BTreeMap::new()));
        let mapped = event_stream.filter_map(move |event_res| {
            let pending = Arc::clone(&pending);
            async move {
                match event_res {
                    Ok(event) => match serde_json::from_str::<AnthropicEvent>(&event.data) {
                        Ok(AnthropicEvent::ContentBlockStart {
                            index,
                            content_block,
                        }) => {
                            if content_block.kind == "tool_use"
                                && let Ok(mut calls) = pending.lock()
                            {
                                calls.insert(
                                    index,
                                    (
                                        content_block.id.unwrap_or_default(),
                                        content_block.name.unwrap_or_default(),
                                        String::new(),
                                    ),
                                );
                            }
                            None
                        }
                        Ok(AnthropicEvent::ContentBlockDelta { index, delta }) => match delta {
                            AnthropicDelta::InputJsonDelta { partial_json } => {
                                if let Ok(mut calls) = pending.lock()
                                    && let Some((_, _, arguments)) = calls.get_mut(&index)
                                {
                                    arguments.push_str(&partial_json);
                                }
                                None
                            }
                            AnthropicDelta::TextDelta { text } => Some(Ok(ChatChunk {
                                content: text,
                                thought: None,
                                is_final: false,
                                finish_reason: None,
                                tool_calls: None,
                            })),
                            AnthropicDelta::ThinkingDelta { thinking } => Some(Ok(ChatChunk {
                                content: String::new(),
                                thought: Some(thinking),
                                is_final: false,
                                finish_reason: None,
                                tool_calls: None,
                            })),
                            AnthropicDelta::Other => None,
                        },
                        Ok(AnthropicEvent::MessageDelta { delta }) => Some(Ok(ChatChunk {
                            content: String::new(),
                            thought: None,
                            is_final: delta.stop_reason.is_some(),
                            finish_reason: delta.stop_reason,
                            tool_calls: None,
                        })),
                        Ok(AnthropicEvent::MessageStop) => Some(Ok(ChatChunk {
                            content: String::new(),
                            thought: None,
                            is_final: true,
                            finish_reason: Some("stop".to_string()),
                            tool_calls: drain_tool_calls(&pending),
                        })),
                        Ok(AnthropicEvent::Unknown) => None,
                        Err(e) => Some(Err(CoreError::infer(
                            "infer.stream_parse_error",
                            false,
                            format!("Failed to parse Anthropic SSE: {e}"),
                            Some(serde_json::json!({ "raw": event.data })),
                        ))),
                    },
                    Err(e) => Some(Err(CoreError::infer(
                        "infer.stream_error",
                        true,
                        format!("SSE stream connection error: {e}"),
                        None,
                    ))),
                }
            }
        });
        Ok(Box::pin(mapped))
    }

    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn provider_type(&self) -> &'static str {
        "cloud_anthropic"
    }
}

#[test]
fn tool_results_follow_the_originating_call() {
    use crate::types::{Message, ToolCall};
    let mut turn = Message::assistant("");
    turn.tool_calls = Some(vec![ToolCall {
        id: "call-1".into(),
        name: "ssp_status".into(),
        arguments: serde_json::json!({}),
    }]);
    let rows = wire_messages(&ChatRequest {
        model: "test".into(),
        messages: vec![
            Message::tool("orphan", "lost"),
            Message::user("Status?"),
            turn,
            Message::tool("idle", "call-1"),
        ],
        system_prompt: None,
        tools: vec![],
        temperature: None,
        max_tokens: None,
        grammar: None,
        reasoning_effort: None,
        stream: true,
    });
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1]["content"][0]["id"], "call-1");
    assert_eq!(rows[2]["content"][0]["tool_use_id"], "call-1");
}
