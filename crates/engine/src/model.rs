//! The seam every model backend plugs into.
use async_trait::async_trait;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text(String),
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        id: String,
        content: String,
        is_error: bool,
    },
    /// Provider-specific content, such as thought signatures, that must go back unchanged.
    Opaque(Value),
}

#[derive(Debug, Clone)]
pub struct Message {
    pub role: Role,
    pub blocks: Vec<Block>,
}

impl Message {
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            blocks: vec![Block::Text(text.into())],
        }
    }
    pub fn assistant(text: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            blocks: vec![Block::Text(text.into())],
        }
    }
}

#[derive(Debug, Clone)]
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

#[derive(Debug, Clone)]
pub struct Request {
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<Tool>,
    /// When set, the reply must be JSON that matches this schema.
    pub json_schema: Option<Value>,
    pub max_tokens: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stop {
    Done,
    ToolUse,
    Length,
    Refused,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Usage {
    /// All input tokens, cached ones included.
    pub input: u64,
    pub output: u64,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.input + self.output
    }
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, o: Self) {
        self.input += o.input;
        self.output += o.output;
    }
}

#[derive(Debug, Clone)]
pub struct Reply {
    pub blocks: Vec<Block>,
    pub stop: Stop,
    pub usage: Usage,
}

impl Reply {
    pub fn text(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("Google rejected the API key. Check it in Settings.")]
    BadKey,
    #[error(
        "Today's free Gemini quota for this model is used up. It resets at midnight Pacific time. Each model has its own quota, so you can also pick another in Settings."
    )]
    DailyLimit,
    #[error("The API is rate limiting or overloaded. Wait a minute and try again.")]
    Busy,
    #[error("Couldn't reach the model: {0}")]
    Network(String),
    #[error("The model rejected the request: {0}")]
    Rejected(String),
    #[error("Local models aren't built yet.")]
    NotAvailable,
}

#[async_trait]
pub trait Model: Send + Sync {
    fn name(&self) -> &str;
    fn context_window(&self) -> u64;
    async fn complete(&self, req: &Request) -> Result<Reply, ModelError>;
}
