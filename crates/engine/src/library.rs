//! Read access to a project's documents.
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DocInfo {
    pub id: i64,
    pub name: String,
    /// The number printed on the first page.
    pub first_page: i64,
    pub page_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub number: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub document_id: i64,
    pub page: i64,
    pub snippet: String,
}

pub trait Library: Send + Sync {
    fn documents(&self) -> anyhow::Result<Vec<DocInfo>>;
    /// Pages by printed number, inclusive.
    fn pages(&self, document_id: i64, from: i64, to: i64) -> anyhow::Result<Vec<Page>>;
    fn search(&self, query: &str) -> anyhow::Result<Vec<Hit>>;
}
