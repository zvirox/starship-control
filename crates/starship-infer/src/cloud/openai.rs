use crate::dispatcher::ProviderHeaders;
use crate::engine::InferenceEngine;
use crate::types::{ChatChunk, ChatRequest, TokenStream, ToolCall};
use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures::StreamExt;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use starship_core::CoreError;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct OpenAiClient {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model_id: String,
    pub provider_type: String,
    http: reqwest::Client,
    http_referer: Option<String>,
    x_title: Option<String>,
}

impl OpenAiClient {
    #[must_use]
    pub fn new(
        base_url: impl Into<String>,
        api_key: Option<String>,
        model_id: impl Into<String>,
        provider_type: impl Into<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            api_key,
            model_id: model_id.into(),
            provider_type: provider_type.into(),
            http: reqwest::Client::new(),
            http_referer: None,
            x_title: None,
        }
    }

    #[must_use]
    pub fn with_headers(mut self, headers: Option<&ProviderHeaders>) -> Self {
        if let Some(headers) = headers {
            self.http_referer.clone_from(&headers.http_referer);
            self.x_title.clone_from(&headers.x_title);
        }
        self
    }
}

#[derive(Serialize)]
struct OpenAiChatPayload<'a> {
    model: &'a str,
    messages: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<serde_json::Value>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<serde_json::Value>,
}

fn wire_messages(req: &ChatRequest) -> Vec<serde_json::Value> {
    use crate::types::Role;
    use serde_json::json;
    let mut out = Vec::new();
    if let Some(system) = &req.system_prompt {
        out.push(json!({"role": "system", "content": system}));
    }
    // Persisted transcripts may contain results from before call IDs were
    // recorded. Never send an orphan tool response to a chat provider.
    let mut pending = std::collections::HashSet::new();
    for m in &req.messages {
        let mut msg = json!({"role": m.role, "content": m.content});
        if let Some(calls) = &m.tool_calls {
            msg["tool_calls"] = calls
                .iter()
                .map(|call| {
                    pending.insert(call.id.as_str());
                    json!({"id": call.id, "type":"function", "function":{
                        "name":call.name, "arguments":call.arguments.to_string()
                    }})
                })
                .collect();
        }
        if m.role == Role::Tool {
            let Some(id) = m.tool_call_id.as_deref().filter(|id| pending.remove(id)) else {
                continue;
            };
            msg["tool_call_id"] = json!(id);
        }
        out.push(msg);
    }
    out
}

#[derive(Deserialize)]
struct OpenAiStreamResponse {
    #[serde(default)]
    choices: Vec<OpenAiChoice>,
    /// `OpenRouter` can send a mid-stream error object instead of choices.
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct OpenAiChoice {
    delta: OpenAiDelta,
    finish_reason: Option<String>,
}

#[derive(Deserialize, Default)]
struct OpenAiDelta {
    content: Option<String>,
    reasoning_content: Option<String>,
    reasoning: Option<String>,
    tool_calls: Option<Vec<OpenAiToolCallDelta>>,
}

#[derive(Deserialize)]
struct OpenAiToolCallDelta {
    index: usize,
    id: Option<String>,
    function: Option<OpenAiFunctionDelta>,
}

#[derive(Deserialize)]
struct OpenAiFunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

/// index -> (id, name, accumulated arguments JSON string)
type PendingCalls = BTreeMap<usize, (String, String, String)>;

fn accumulate_tool_calls(pending: &Mutex<PendingCalls>, deltas: Vec<OpenAiToolCallDelta>) {
    let Ok(mut calls) = pending.lock() else {
        return;
    };
    for delta in deltas {
        let entry = calls
            .entry(delta.index)
            .or_insert_with(|| (String::new(), String::new(), String::new()));
        if let Some(id) = delta.id {
            entry.0 = id;
        }
        if let Some(function) = delta.function {
            if let Some(name) = function.name {
                entry.1 = name;
            }
            if let Some(args) = function.arguments {
                entry.2.push_str(&args);
            }
        }
    }
}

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
                arguments: serde_json::from_str(&arguments).unwrap_or(serde_json::Value::Null),
            })
            .collect(),
    )
}

#[async_trait]
impl InferenceEngine for OpenAiClient {
    async fn stream_chat(&self, req: ChatRequest) -> Result<TokenStream, CoreError> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));

        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Some(ref key) = self.api_key {
            let auth_val = format!("Bearer {key}");
            if let Ok(header_val) = HeaderValue::from_str(&auth_val) {
                headers.insert(AUTHORIZATION, header_val);
            }
        }
        if let Some(ref referer) = self.http_referer
            && let Ok(value) = HeaderValue::from_str(referer)
        {
            headers.insert("HTTP-Referer", value);
        }
        if let Some(ref title) = self.x_title
            && let Ok(value) = HeaderValue::from_str(title)
        {
            headers.insert("X-Title", value);
        }

        let effort = req
            .reasoning_effort
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty() && *v != "auto");
        let is_openrouter = self.provider_type == "cloud_openrouter";
        let reasoning_effort =
            if !is_openrouter && matches!(effort, Some("low" | "medium" | "high")) {
                effort
            } else {
                None
            };
        let reasoning = if is_openrouter {
            match effort {
                Some("off") => Some(serde_json::json!({ "enabled": false })),
                Some(lvl @ ("low" | "medium" | "high")) => {
                    Some(serde_json::json!({ "effort": lvl }))
                }
                _ => None,
            }
        } else {
            None
        };

        let payload = OpenAiChatPayload {
            model: &self.model_id,
            messages: wire_messages(&req),
            tools: req
                .tools
                .iter()
                .map(|tool| serde_json::json!({"type":"function","function":tool}))
                .collect(),
            stream: true,
            temperature: req.temperature,
            max_tokens: req.max_tokens,
            reasoning_effort,
            reasoning,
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
                    format!("Failed to reach OpenAI-compatible endpoint at {url}: {e}"),
                    None,
                )
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(CoreError::infer(
                "infer.cloud_auth_failed",
                status.as_u16() == 429 || status.is_server_error(),
                format!("OpenAI API error ({status}): {text}"),
                Some(serde_json::json!({ "status": status.as_u16() })),
            ));
        }

        let event_stream = response.bytes_stream().eventsource();
        let pending: Arc<Mutex<PendingCalls>> = Arc::new(Mutex::new(BTreeMap::new()));
        let mapped_stream = event_stream.map(move |event_result| {
            let pending = Arc::clone(&pending);
            match event_result {
                Ok(event) => {
                    let data = event.data;
                    // OpenRouter keep-alive comments start with ':' and are not payloads.
                    if data.trim_start().starts_with(':') {
                        return Ok(ChatChunk {
                            content: String::new(),
                            thought: None,
                            is_final: false,
                            finish_reason: None,
                            tool_calls: None,
                        });
                    }
                    if data == "[DONE]" {
                        return Ok(ChatChunk {
                            content: String::new(),
                            thought: None,
                            is_final: true,
                            finish_reason: Some("stop".to_string()),
                            tool_calls: drain_tool_calls(&pending),
                        });
                    }

                    match serde_json::from_str::<OpenAiStreamResponse>(&data) {
                        Ok(resp) => {
                            if let Some(error) = resp.error {
                                let message = error
                                    .get("message")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("Stream error reported by provider");
                                return Err(CoreError::infer(
                                    "infer.stream_error",
                                    false,
                                    message.to_string(),
                                    Some(serde_json::json!({ "provider_error": error })),
                                ));
                            }
                            let choice = resp.choices.into_iter().next();
                            let (content, thought, finish_reason, tool_deltas) =
                                choice.map_or((String::new(), None, None, Vec::new()), |c| {
                                    (
                                        c.delta.content.unwrap_or_default(),
                                        c.delta.reasoning_content.or(c.delta.reasoning),
                                        c.finish_reason,
                                        c.delta.tool_calls.unwrap_or_default(),
                                    )
                                });
                            accumulate_tool_calls(&pending, tool_deltas);
                            let is_final = finish_reason.is_some();
                            Ok(ChatChunk {
                                content,
                                thought,
                                is_final,
                                finish_reason,
                                tool_calls: if is_final {
                                    drain_tool_calls(&pending)
                                } else {
                                    None
                                },
                            })
                        }
                        Err(e) => Err(CoreError::infer(
                            "infer.stream_parse_error",
                            false,
                            format!("Failed to parse SSE payload: {e}"),
                            Some(serde_json::json!({ "raw": data })),
                        )),
                    }
                }
                Err(e) => Err(CoreError::infer(
                    "infer.stream_error",
                    true,
                    format!("SSE stream connection error: {e}"),
                    None,
                )),
            }
        });
        Ok(Box::pin(mapped_stream))
    }

    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn provider_type(&self) -> &str {
        &self.provider_type
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_mid_stream_error_object_is_typed() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stub");
        let port = listener.local_addr().expect("port").port();
        let body = "data: {\"error\":{\"message\":\"model overloaded\"}}\n\ndata: [DONE]\n\n";
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut reader = BufReader::new(&mut socket);
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut buffer = vec![0; length];
            reader.read_exact(&mut buffer).await.unwrap();
            let posted: serde_json::Value = serde_json::from_slice(&buffer).unwrap();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.expect("write");
            assert_eq!(posted["messages"][0]["content"], "Use connected apps");
            assert_eq!(posted["tools"][0]["function"]["name"], "ssp_capture_status");
        });
        let client = OpenAiClient::new(
            format!("http://127.0.0.1:{port}"),
            None,
            "stub",
            "cloud_openai",
        );
        let request = ChatRequest {
            model: "stub".to_string(),
            messages: vec![crate::types::Message::user("hello")],
            system_prompt: Some("Use connected apps".into()),
            temperature: None,
            max_tokens: None,
            tools: vec![crate::types::ToolDefinition {
                name: "ssp_capture_status".into(),
                description: "Check capture".into(),
                parameters: serde_json::json!({"type":"object"}),
            }],
            grammar: None,
            reasoning_effort: None,
            stream: true,
        };
        let mut stream = client.stream_chat(request).await.expect("stream");
        let error = stream
            .next()
            .await
            .expect("chunk")
            .expect_err("typed error");
        server.await.expect("stub");
        assert_eq!(error.code, "infer.stream_error");
        assert!(error.user_message.contains("model overloaded"));
    }

    #[test]
    fn test_tool_call_deltas_accumulate_into_a_complete_call() {
        let pending = Mutex::new(BTreeMap::new());
        accumulate_tool_calls(
            &pending,
            vec![
                OpenAiToolCallDelta {
                    index: 0,
                    id: Some("call-1".to_string()),
                    function: Some(OpenAiFunctionDelta {
                        name: Some("atp:tuneup.get_health".to_string()),
                        arguments: None,
                    }),
                },
                OpenAiToolCallDelta {
                    index: 0,
                    id: None,
                    function: Some(OpenAiFunctionDelta {
                        name: None,
                        arguments: Some("{\"categories\":[\"package\"]}".to_string()),
                    }),
                },
            ],
        );
        let calls = drain_tool_calls(&pending).expect("one complete tool call");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call-1");
        assert_eq!(calls[0].name, "atp:tuneup.get_health");
        assert_eq!(calls[0].arguments["categories"][0], "package");
        assert!(drain_tool_calls(&pending).is_none());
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
    assert_eq!(rows[1]["tool_calls"][0]["id"], "call-1");
    assert_eq!(rows[2]["tool_call_id"], "call-1");
}
