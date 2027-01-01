//! Gemini over its OpenAI-compatible chat API, paced for the free tier.
//!
//! Google doesn't publish the free limits for text models. They are per
//! project and per model, so this waits when told to and reports a used-up
//! daily quota instead of retrying it.
use crate::model::*;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/openai";
const ATTEMPTS: u64 = 5;
const LONGEST_WAIT: u64 = 90;

pub type Notice = Arc<dyn Fn(String) + Send + Sync>;

pub struct Gemini {
    http: reqwest::Client,
    key: String,
    model: String,
    base_url: String,
    notice: Option<Notice>,
}

impl Gemini {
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
            notice: None,
        }
    }

    /// Called when a rate limit makes a run wait, so the wait can be shown.
    pub fn on_wait(mut self, notice: Notice) -> Self {
        self.notice = Some(notice);
        self
    }

    /// Lists models, which costs nothing and shows whether the key works.
    pub async fn check_key(&self) -> Result<(), ModelError> {
        let res = self
            .http
            .get(format!("{}/models", self.base_url))
            .bearer_auth(&self.key)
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

/// The error object, which Google sometimes wraps in a list.
fn error_body(body: &str) -> Value {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let v = if v.is_array() { v[0].clone() } else { v };
    v["error"].clone()
}

fn error_for(status: u16, body: &str) -> ModelError {
    let error = error_body(body);
    let message = error["message"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| format!("HTTP {status}"));
    let daily = || {
        let all = error.to_string().to_lowercase();
        ["perday", "per day", "daily", "quota_exceeded"]
            .iter()
            .any(|s| all.contains(s))
    };
    match status {
        401 => ModelError::BadKey,
        400 | 403 if message.to_lowercase().contains("api key") => ModelError::BadKey,
        429 if daily() => ModelError::DailyLimit,
        429 | 500.. => ModelError::Busy,
        _ => ModelError::Rejected(message),
    }
}

/// Seconds the API asked us to wait, from a `retryDelay` such as "37s".
fn asked_wait(body: &str) -> Option<u64> {
    error_body(body)["details"]
        .as_array()?
        .iter()
        .find_map(|d| {
            d["retryDelay"]
                .as_str()?
                .strip_suffix('s')?
                .parse::<f64>()
                .ok()
        })
        .map(|s| s.ceil() as u64)
}

/// Gemini's schema support is a subset. The app checks tool input and verdicts
/// itself, so nothing is lost by leaving this out.
fn plain_schema(v: &Value) -> Value {
    match v {
        Value::Object(o) => o
            .iter()
            .filter(|(k, _)| *k != "additionalProperties")
            .map(|(k, v)| (k.clone(), plain_schema(v)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Value::Array(a) => a.iter().map(plain_schema).collect(),
        v => v.clone(),
    }
}

fn push_message(out: &mut Vec<Value>, m: &Message) {
    // A reply goes back exactly as it came. Its tool calls carry thought
    // signatures, and Gemini rejects the next request without them.
    if let Some(raw) = m.blocks.iter().find_map(|b| match b {
        Block::Opaque(v) => Some(v),
        _ => None,
    }) {
        out.push(raw.clone());
        return;
    }
    let mut text = vec![];
    for b in &m.blocks {
        match b {
            Block::Text(t) => text.push(t.as_str()),
            Block::ToolResult {
                id,
                content,
                is_error,
            } => {
                let content = if *is_error {
                    format!("Error: {content}")
                } else {
                    content.clone()
                };
                out.push(json!({"role": "tool", "tool_call_id": id, "content": content}));
            }
            Block::ToolUse { .. } | Block::Opaque(_) => {}
        }
    }
    if !text.is_empty() {
        let role = if m.role == Role::User {
            "user"
        } else {
            "assistant"
        };
        out.push(json!({"role": role, "content": text.join("\n")}));
    }
}

fn body(model: &str, req: &Request) -> Value {
    let mut messages = vec![json!({"role": "system", "content": req.system})];
    for m in &req.messages {
        push_message(&mut messages, m);
    }
    let mut body = json!({
        "model": model,
        "max_tokens": req.max_tokens,
        "messages": messages,
    });
    if !req.tools.is_empty() {
        body["tools"] = req
            .tools
            .iter()
            .map(|t| {
                let mut f = json!({"name": t.name, "description": t.description});
                if t.schema["properties"]
                    .as_object()
                    .is_some_and(|p| !p.is_empty())
                {
                    f["parameters"] = plain_schema(&t.schema);
                }
                json!({"type": "function", "function": f})
            })
            .collect();
    }
    if let Some(schema) = &req.json_schema {
        body["response_format"] = json!({
            "type": "json_schema",
            "json_schema": {"name": "reply", "schema": plain_schema(schema)},
        });
    }
    body
}

fn parse(v: &Value) -> Result<Reply, ModelError> {
    let choice = &v["choices"][0];
    let message = &choice["message"];
    let finish = choice["finish_reason"].as_str().unwrap_or_default();
    let refused = finish.starts_with("content_filter");
    if !message.is_object() && !refused {
        return Err(ModelError::Rejected("the reply had no content".into()));
    }
    let mut blocks = vec![];
    if let Some(t) = message["content"].as_str().filter(|t| !t.is_empty()) {
        blocks.push(Block::Text(t.into()));
    }
    let calls = message["tool_calls"].as_array();
    for c in calls.into_iter().flatten() {
        let raw = c["function"]["arguments"].as_str().unwrap_or("{}");
        blocks.push(Block::ToolUse {
            id: c["id"].as_str().unwrap_or_default().into(),
            name: c["function"]["name"].as_str().unwrap_or_default().into(),
            // Arguments that aren't JSON stay a string, which the tool then
            // refuses with a reason the model can act on.
            input: serde_json::from_str(raw).unwrap_or_else(|_| raw.into()),
        });
    }
    let called = calls.is_some_and(|c| !c.is_empty());
    if message.is_object() {
        blocks.push(Block::Opaque(message.clone()));
    }
    let n = |k: &str| v["usage"][k].as_u64().unwrap_or(0);
    let input = n("prompt_tokens");
    Ok(Reply {
        blocks,
        stop: match finish {
            _ if refused => Stop::Refused,
            "length" => Stop::Length,
            _ if called => Stop::ToolUse,
            _ => Stop::Done,
        },
        usage: Usage {
            input,
            // The total also counts thinking, which completion_tokens may not.
            output: n("completion_tokens").max(n("total_tokens").saturating_sub(input)),
        },
    })
}

#[async_trait]
impl Model for Gemini {
    fn name(&self) -> &str {
        &self.model
    }
    fn context_window(&self) -> u64 {
        1_048_576
    }

    async fn complete(&self, req: &Request) -> Result<Reply, ModelError> {
        let body = body(&self.model, req);
        let mut attempt = 0;
        loop {
            attempt += 1;
            let began = Instant::now();
            let sent = self
                .http
                .post(format!("{}/chat/completions", self.base_url))
                .bearer_auth(&self.key)
                .json(&body)
                .send()
                .await;
            let (error, wait) = match sent {
                Ok(res) if res.status().is_success() => {
                    let v = res
                        .json()
                        .await
                        .map_err(|e| ModelError::Network(e.without_url().to_string()))?;
                    let reply = parse(&v)?;
                    tracing::info!(
                        model = %self.model,
                        attempt,
                        ms = began.elapsed().as_millis() as u64,
                        input_tokens = reply.usage.input,
                        output_tokens = reply.usage.output,
                        stop = ?reply.stop,
                        "model replied"
                    );
                    return Ok(reply);
                }
                Ok(res) => {
                    let header = res
                        .headers()
                        .get("retry-after")
                        .and_then(|h| h.to_str().ok()?.parse::<u64>().ok());
                    let status = res.status().as_u16();
                    let text = res.text().await.unwrap_or_default();
                    // A per-minute limit needs longer than an ordinary hiccup.
                    let usual = if status == 429 {
                        15 * attempt
                    } else {
                        1 << attempt
                    };
                    (
                        error_for(status, &text),
                        header.or_else(|| asked_wait(&text)).unwrap_or(usual),
                    )
                }
                Err(e) => (
                    ModelError::Network(e.without_url().to_string()),
                    1 << attempt,
                ),
            };
            let retry = matches!(error, ModelError::Busy | ModelError::Network(_));
            if !retry || attempt >= ATTEMPTS || wait > LONGEST_WAIT {
                tracing::warn!(model = %self.model, attempt, "model call failed: {error}");
                return Err(error);
            }
            tracing::warn!(model = %self.model, attempt, wait, "model call failed, retrying: {error}");
            if let Some(notice) = self.notice.as_ref().filter(|_| wait >= 5) {
                notice(format!(
                    "Gemini is busy or rate limited. Waiting {wait} seconds"
                ));
            }
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_go_back_with_their_signatures() {
        let message = json!({"role": "assistant", "content": null, "tool_calls": [{
            "id": "c1", "type": "function",
            "function": {"name": "search", "arguments": "{\"query\":\"release\"}"},
            "extra_content": {"google": {"thought_signature": "abc"}}
        }]});
        let reply = parse(&json!({
            "choices": [{"message": message, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 100, "completion_tokens": 5, "total_tokens": 125}
        }))
        .unwrap();
        assert_eq!(reply.stop, Stop::ToolUse);
        assert_eq!(
            reply.usage,
            Usage {
                input: 100,
                output: 25
            }
        );
        assert!(
            matches!(&reply.blocks[0], Block::ToolUse { input, .. } if input["query"] == "release")
        );
        let req = Request {
            system: "s".into(),
            messages: vec![
                Message::user("q"),
                Message {
                    role: Role::Assistant,
                    blocks: reply.blocks,
                },
                Message {
                    role: Role::User,
                    blocks: vec![
                        Block::ToolResult {
                            id: "c1".into(),
                            content: "no".into(),
                            is_error: true,
                        },
                        Block::Text("hurry".into()),
                    ],
                },
            ],
            tools: vec![
                Tool {
                    name: "search",
                    description: "d",
                    schema: json!({"type": "object", "additionalProperties": false,
                        "properties": {"query": {"type": "string"}}}),
                },
                Tool {
                    name: "list",
                    description: "d",
                    schema: json!({"type": "object", "properties": {}}),
                },
            ],
            json_schema: None,
            max_tokens: 10,
        };
        let b = body("m", &req);
        assert_eq!(b["messages"][2], message);
        assert_eq!(
            b["messages"][3],
            json!({"role": "tool", "tool_call_id": "c1", "content": "Error: no"})
        );
        assert_eq!(b["messages"][4]["role"], "user");
        assert!(!b["tools"].to_string().contains("additionalProperties"));
        assert!(b["tools"][1]["function"].get("parameters").is_none());
    }

    #[test]
    fn broken_and_refused_replies_are_not_answers() {
        let r = parse(
            &json!({"choices": [{"finish_reason": "tool_calls", "message": {
            "tool_calls": [{"id": "c", "function": {"name": "search", "arguments": "{\"que"}}]}}]}),
        )
        .unwrap();
        assert!(matches!(
            &r.blocks[0],
            Block::ToolUse {
                input: Value::String(_),
                ..
            }
        ));
        let r = parse(&json!({"choices": [{"finish_reason": "content_filter: SAFETY"}]})).unwrap();
        assert_eq!(r.stop, Stop::Refused);
        assert!(parse(&json!({})).is_err());
    }

    #[test]
    fn errors_are_sorted() {
        assert!(matches!(error_for(401, ""), ModelError::BadKey));
        // What the real API returned for a made-up key on 2026-12-28.
        let bad = r#"{"error":{"code":400,"message":"Please pass a valid API key","status":"INVALID_ARGUMENT"}}"#;
        assert!(matches!(error_for(400, bad), ModelError::BadKey));
        assert!(matches!(error_for(400, "{}"), ModelError::Rejected(_)));
        assert!(matches!(error_for(503, ""), ModelError::Busy));

        let limit = |id: &str| {
            format!(
                r#"[{{"error":{{"message":"Quota","details":[{{"violations":[{{"quotaId":"{id}"}}]}},{{"retryDelay":"36.2s"}}]}}}}]"#
            )
        };
        let minute = limit("RequestsPerMinutePerProject-FreeTier");
        assert!(matches!(error_for(429, &minute), ModelError::Busy));
        assert_eq!(asked_wait(&minute), Some(37));
        assert!(matches!(
            error_for(429, &limit("RequestsPerDayPerProject-FreeTier")),
            ModelError::DailyLimit
        ));
    }
}
