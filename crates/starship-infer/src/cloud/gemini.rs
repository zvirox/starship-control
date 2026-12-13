use crate::engine::InferenceEngine;
use crate::types::{ChatChunk, ChatRequest, TokenStream, ToolCall};
use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures::StreamExt;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use starship_core::CoreError;

#[derive(Debug, Clone)]
pub struct GeminiClient {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model_id: String,
    http: reqwest::Client,
}

impl GeminiClient {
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
struct GeminiPayload<'a> {
    contents: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_instruction: Option<GeminiSystemInstruction<'a>>,
    #[serde(rename = "generationConfig", skip_serializing_if = "Option::is_none")]
    generation_config: Option<serde_json::Value>,
}

#[derive(Serialize)]
struct GeminiSystemInstruction<'a> {
    parts: Vec<GeminiPart<'a>>,
}

fn wire_contents(req: &ChatRequest) -> Vec<serde_json::Value> {
    use crate::types::Role;
    use serde_json::json;
    let mut out = Vec::new();
    let mut pending = std::collections::HashMap::new();
    for m in &req.messages {
        let mut parts = Vec::new();
        let role = if m.role == Role::Assistant {
            "model"
        } else {
            "user"
        };
        if m.role == Role::Tool {
            let Some(name) = m.tool_call_id.as_deref().and_then(|id| pending.remove(id)) else {
                continue;
            };
            parts.push(json!({"functionResponse":{"name":name,"response":{"result":m.content}}}));
        } else {
            if !m.content.is_empty() {
                parts.push(json!({"text":m.content}));
            }
            for call in m.tool_calls.iter().flatten() {
                pending.insert(call.id.as_str(), call.name.as_str());
                parts.push(json!({"functionCall":{"name":call.name,"args":call.arguments}}));
            }
        }
        if !parts.is_empty() {
            out.push(json!({"role":role,"parts":parts}));
        }
    }
    out
}

#[derive(Serialize)]
struct GeminiPart<'a> {
    text: &'a str,
}

#[derive(Deserialize)]
struct GeminiResponse {
    candidates: Option<Vec<GeminiCandidate>>,
}

#[derive(Deserialize)]
struct GeminiCandidate {
    content: Option<GeminiContentResponse>,
    #[serde(rename = "finishReason")]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct GeminiContentResponse {
    parts: Option<Vec<GeminiPartResponse>>,
}

#[derive(Deserialize)]
struct GeminiPartResponse {
    text: Option<String>,
    #[serde(rename = "functionCall")]
    function_call: Option<GeminiFunctionCall>,
}

#[derive(Deserialize)]
struct GeminiFunctionCall {
    name: String,
    args: Option<serde_json::Value>,
}

#[async_trait]
impl InferenceEngine for GeminiClient {
    async fn stream_chat(&self, req: ChatRequest) -> Result<TokenStream, CoreError> {
        let key_param = self
            .api_key
            .as_ref()
            .map_or_else(String::new, |k| format!("&key={k}"));

        let url = format!(
            "{}/models/{}:streamGenerateContent?alt=sse{}",
            self.base_url.trim_end_matches('/'),
            self.model_id,
            key_param
        );

        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));

        let contents = wire_contents(&req);
        let system_instruction = req
            .system_prompt
            .as_deref()
            .map(|text| GeminiSystemInstruction {
                parts: vec![GeminiPart { text }],
            });

        let generation_config = match req.reasoning_effort.as_deref() {
            Some("off") => Some(serde_json::json!({ "thinkingConfig": { "thinkingBudget": 0 } })),
            Some("low") => {
                Some(serde_json::json!({ "thinkingConfig": { "thinkingBudget": 1024 } }))
            }
            Some("medium") => {
                Some(serde_json::json!({ "thinkingConfig": { "thinkingBudget": 4096 } }))
            }
            Some("high") => {
                Some(serde_json::json!({ "thinkingConfig": { "thinkingBudget": 8192 } }))
            }
            _ => None,
        };
        let payload = GeminiPayload {
            contents,
            system_instruction,
            tools: if req.tools.is_empty() {
                vec![]
            } else {
                vec![serde_json::json!({"functionDeclarations":req.tools})]
            },
            generation_config,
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
                    format!("Failed to reach Gemini endpoint at {url}: {e}"),
                    None,
                )
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(CoreError::infer(
                "infer.cloud_auth_failed",
                status.as_u16() == 429 || status.is_server_error(),
                format!("Gemini API error ({status}): {text}"),
                Some(serde_json::json!({ "status": status.as_u16() })),
            ));
        }

        let event_stream = response.bytes_stream().eventsource();
        let mapped = event_stream.filter_map(|event_res| async move {
            match event_res {
                Ok(event) => match serde_json::from_str::<GeminiResponse>(&event.data) {
                    Ok(resp) => {
                        if let Some(candidate) = resp.candidates.and_then(|mut c| c.pop()) {
                            let mut text_content = String::new();
                            let mut tool_calls = Vec::new();
                            if let Some(parts) = candidate.content.and_then(|c| c.parts) {
                                for p in parts {
                                    if let Some(t) = p.text {
                                        text_content.push_str(&t);
                                    }
                                    if let Some(call) = p.function_call {
                                        tool_calls.push(ToolCall {
                                            id: call.name.clone(),
                                            name: call.name,
                                            arguments: call
                                                .args
                                                .unwrap_or_else(|| serde_json::json!({})),
                                        });
                                    }
                                }
                            }

                            let is_final = candidate.finish_reason.is_some();
                            Some(Ok(ChatChunk {
                                content: text_content,
                                thought: None,
                                is_final,
                                finish_reason: candidate.finish_reason,
                                tool_calls: if tool_calls.is_empty() {
                                    None
                                } else {
                                    Some(tool_calls)
                                },
                            }))
                        } else {
                            None
                        }
                    }
                    Err(e) => Some(Err(CoreError::infer(
                        "infer.stream_parse_error",
                        false,
                        format!("Failed to parse Gemini SSE: {e}"),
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
        });

        Ok(Box::pin(mapped))
    }

    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn provider_type(&self) -> &'static str {
        "cloud_gemini"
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
    let rows = wire_contents(&ChatRequest {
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
    assert_eq!(rows[1]["parts"][0]["functionCall"]["name"], "ssp_status");
    assert_eq!(
        rows[2]["parts"][0]["functionResponse"]["name"],
        "ssp_status"
    );
}
