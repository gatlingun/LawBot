//! Claude over the Messages API.
use crate::model::*;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::time::Duration;

pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
const ATTEMPTS: u32 = 4;

pub struct Claude {
    http: reqwest::Client,
    key: String,
    model: String,
    base_url: String,
}

impl Claude {
    pub fn new(
        key: impl Into<String>,
        model: impl Into<String>,
        base_url: impl Into<String>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(600))
            .build()
            .expect("HTTP client");
        Self {
            http,
            key: key.into(),
            model: model.into(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
        }
    }

    /// A free call that shows whether the key works.
    pub async fn check_key(&self) -> Result<(), ModelError> {
        let res = self
            .http
            .get(format!("{}/v1/models?limit=1", self.base_url))
            .header("x-api-key", &self.key)
            .header("anthropic-version", "2023-06-01")
            .send()
            .await
            .map_err(|e| ModelError::Network(e.without_url().to_string()))?;
        let status = res.status().as_u16();
        if res.status().is_success() {
            return Ok(());
        }
        Err(error_for(status, &res.text().await.unwrap_or_default()))
    }
}

fn error_for(status: u16, body: &str) -> ModelError {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(String::from))
        .unwrap_or_else(|| format!("HTTP {status}"));
    match status {
        401 => ModelError::BadKey,
        402 => ModelError::Billing(message),
        400 if message.contains("credit balance") => ModelError::Billing(message),
        429 => ModelError::Busy,
        500.. => ModelError::Busy,
        _ => ModelError::Rejected(message),
    }
}

fn block_to_json(b: &Block) -> Value {
    match b {
        Block::Text(t) => json!({"type": "text", "text": t}),
        Block::ToolUse { id, name, input } => {
            json!({"type": "tool_use", "id": id, "name": name, "input": input})
        }
        Block::ToolResult {
            id,
            content,
            is_error,
        } => {
            json!({"type": "tool_result", "tool_use_id": id, "content": content, "is_error": is_error})
        }
        Block::Opaque(v) => v.clone(),
    }
}

fn block_from_json(v: Value) -> Block {
    match v["type"].as_str() {
        Some("text") => Block::Text(v["text"].as_str().unwrap_or_default().to_string()),
        Some("tool_use") => Block::ToolUse {
            id: v["id"].as_str().unwrap_or_default().to_string(),
            name: v["name"].as_str().unwrap_or_default().to_string(),
            input: v["input"].clone(),
        },
        _ => Block::Opaque(v),
    }
}

pub(crate) fn body(model: &str, req: &Request) -> Value {
    let mut messages: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            json!({
                "role": if m.role == Role::User { "user" } else { "assistant" },
                "content": m.blocks.iter().map(block_to_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut system = json!({"type": "text", "text": req.system});
    // Cache the fixed prefix and the conversation so far, so each step of the
    // loop doesn't pay full price for pages the model already read.
    if !req.tools.is_empty() {
        system["cache_control"] = json!({"type": "ephemeral"});
        if let Some(last) = messages
            .last_mut()
            .and_then(|m| m["content"].as_array_mut()?.last_mut())
        {
            last["cache_control"] = json!({"type": "ephemeral"});
        }
    }
    let mut body = json!({
        "model": model,
        "max_tokens": req.max_tokens,
        "system": [system],
        "messages": messages,
    });
    if !req.tools.is_empty() {
        body["tools"] = req
            .tools
            .iter()
            .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.schema, "strict": true}))
            .collect();
    }
    if let Some(schema) = &req.json_schema {
        body["output_config"] = json!({"format": {"type": "json_schema", "schema": schema}});
    }
    body
}

fn parse(mut v: Value) -> Result<Reply, ModelError> {
    let Value::Array(content) = v["content"].take() else {
        return Err(ModelError::Rejected("the reply had no content".into()));
    };
    let n = |k: &str| v["usage"][k].as_u64().unwrap_or(0);
    Ok(Reply {
        blocks: content.into_iter().map(block_from_json).collect(),
        stop: match v["stop_reason"].as_str() {
            Some("tool_use") => Stop::ToolUse,
            Some("max_tokens" | "model_context_window_exceeded") => Stop::Length,
            Some("refusal") => Stop::Refused,
            _ => Stop::Done,
        },
        usage: Usage {
            input: n("input_tokens")
                + n("cache_read_input_tokens")
                + n("cache_creation_input_tokens"),
            output: n("output_tokens"),
        },
    })
}

#[async_trait]
impl Model for Claude {
    fn name(&self) -> &str {
        &self.model
    }
    fn context_window(&self) -> u64 {
        1_000_000
    }

    async fn complete(&self, req: &Request) -> Result<Reply, ModelError> {
        let body = body(&self.model, req);
        let mut attempt = 0;
        loop {
            attempt += 1;
            let sent = self
                .http
                .post(format!("{}/v1/messages", self.base_url))
                .header("x-api-key", &self.key)
                .header("anthropic-version", "2023-06-01")
                .json(&body)
                .send()
                .await;
            let (error, wait) = match sent {
                Ok(res) if res.status().is_success() => {
                    let v = res
                        .json()
                        .await
                        .map_err(|e| ModelError::Network(e.without_url().to_string()))?;
                    return parse(v);
                }
                Ok(res) => {
                    let wait = res
                        .headers()
                        .get("retry-after")
                        .and_then(|h| h.to_str().ok()?.parse::<u64>().ok());
                    let status = res.status().as_u16();
                    (
                        error_for(status, &res.text().await.unwrap_or_default()),
                        wait,
                    )
                }
                Err(e) => (ModelError::Network(e.without_url().to_string()), None),
            };
            let retry = matches!(error, ModelError::Busy | ModelError::Network(_));
            if !retry || attempt >= ATTEMPTS {
                return Err(error);
            }
            let secs = wait.unwrap_or(1 << attempt).min(60);
            tracing::warn!(attempt, secs, "model call failed, retrying: {error}");
            tokio::time::sleep(Duration::from_secs(secs)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_goes_back_unchanged_and_tools_are_strict() {
        let thinking = json!({"type": "thinking", "thinking": "", "signature": "abc"});
        let reply = parse(json!({
            "content": [thinking, {"type": "tool_use", "id": "t1", "name": "search", "input": {"query": "release"}}],
            "stop_reason": "tool_use",
            "usage": {"input_tokens": 10, "cache_read_input_tokens": 90, "output_tokens": 5}
        }))
        .unwrap();
        assert_eq!(
            reply.usage,
            Usage {
                input: 100,
                output: 5
            }
        );
        let req = Request {
            system: "s".into(),
            messages: vec![
                Message::user("q"),
                Message {
                    role: Role::Assistant,
                    blocks: reply.blocks,
                },
            ],
            tools: vec![Tool {
                name: "search",
                description: "d",
                schema: json!({}),
            }],
            json_schema: None,
            max_tokens: 10,
        };
        let b = body("m", &req);
        assert_eq!(b["messages"][1]["content"][0], thinking);
        assert_eq!(b["tools"][0]["strict"], true);
        // Current Sonnet and Opus models reject a forced tool choice.
        assert!(b.get("tool_choice").is_none());
    }

    #[test]
    fn errors_are_sorted() {
        assert!(matches!(error_for(401, ""), ModelError::BadKey));
        assert!(matches!(error_for(529, ""), ModelError::Busy));
        let low = r#"{"error":{"message":"Your credit balance is too low"}}"#;
        assert!(matches!(error_for(400, low), ModelError::Billing(_)));
    }
}
