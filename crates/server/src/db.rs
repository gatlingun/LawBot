//! SQLite storage. Everything lives in one file in the data folder.
use anyhow::Context;
use engine::library::{DocInfo, Hit, Library, Page};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

pub struct Db(Mutex<Connection>);

#[derive(Serialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
}

#[derive(Serialize, Clone)]
pub struct Run {
    pub id: i64,
    pub question: String,
    pub workflow: Option<String>,
    pub model: String,
    /// running, done, failed or stopped
    pub status: String,
    pub events: serde_json::Value,
}

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS projects (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS documents (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  first_page INTEGER NOT NULL DEFAULT 1,
  page_count INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS pages (
  id INTEGER PRIMARY KEY,
  document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL,
  text TEXT NOT NULL,
  UNIQUE (document_id, idx)
);
CREATE VIRTUAL TABLE IF NOT EXISTS pages_fts USING fts5(text, content='pages', content_rowid='id', tokenize='porter unicode61');
CREATE TRIGGER IF NOT EXISTS pages_ai AFTER INSERT ON pages BEGIN
  INSERT INTO pages_fts(rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER IF NOT EXISTS pages_ad AFTER DELETE ON pages BEGIN
  INSERT INTO pages_fts(pages_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;
CREATE TABLE IF NOT EXISTS runs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  question TEXT NOT NULL,
  workflow TEXT,
  model TEXT NOT NULL,
  status TEXT NOT NULL,
  events TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

fn doc_row(r: &rusqlite::Row) -> rusqlite::Result<DocInfo> {
    Ok(DocInfo {
        id: r.get(0)?,
        name: r.get(1)?,
        first_page: r.get(2)?,
        page_count: r.get(3)?,
    })
}

fn run_row(r: &rusqlite::Row) -> rusqlite::Result<Run> {
    Ok(Run {
        id: r.get(0)?,
        question: r.get(1)?,
        workflow: r.get(2)?,
        model: r.get(3)?,
        status: r.get(4)?,
        events: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
    })
}
const RUN: &str = "SELECT id, question, workflow, model, status, events FROM runs";

impl Db {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let c = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        c.execute_batch(SCHEMA)?;
        // Anything still marked running was cut off by a restart.
        c.execute(
            "UPDATE runs SET status = 'failed', events = '[{\"type\":\"failed\",\"message\":\"The app restarted during this run.\"}]' WHERE status = 'running'",
            [],
        )?;
        Ok(Self(Mutex::new(c)))
    }

    fn c(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn projects(&self) -> anyhow::Result<Vec<Project>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id, name FROM projects ORDER BY id DESC")?;
        Ok(s.query_map([], |r| {
            Ok(Project {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        })?
        .collect::<Result<_, _>>()?)
    }

    pub fn project(&self, id: i64) -> anyhow::Result<Option<Project>> {
        Ok(self
            .c()
            .query_row("SELECT id, name FROM projects WHERE id = ?", [id], |r| {
                Ok(Project {
                    id: r.get(0)?,
                    name: r.get(1)?,
                })
            })
            .optional()?)
    }

    pub fn add_project(&self, name: &str) -> anyhow::Result<i64> {
        let c = self.c();
        c.execute("INSERT INTO projects (name) VALUES (?)", [name])?;
        Ok(c.last_insert_rowid())
    }

    pub fn delete_project(&self, id: i64) -> anyhow::Result<bool> {
        Ok(self
            .c()
            .execute("DELETE FROM projects WHERE id = ?", [id])?
            > 0)
    }

    pub fn documents(&self, project: i64) -> anyhow::Result<Vec<DocInfo>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id, name, first_page, page_count FROM documents WHERE project_id = ? ORDER BY id")?;
        Ok(s.query_map([project], doc_row)?.collect::<Result<_, _>>()?)
    }

    pub fn document(&self, id: i64) -> anyhow::Result<Option<DocInfo>> {
        Ok(self
            .c()
            .query_row(
                "SELECT id, name, first_page, page_count FROM documents WHERE id = ?",
                [id],
                doc_row,
            )
            .optional()?)
    }

    pub fn add_document(&self, project: i64, name: &str, pages: &[String]) -> anyhow::Result<i64> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO documents (project_id, name, page_count) VALUES (?, ?, ?)",
            params![project, name, pages.len() as i64],
        )?;
        let id = tx.last_insert_rowid();
        for (i, t) in pages.iter().enumerate() {
            tx.execute(
                "INSERT INTO pages (document_id, idx, text) VALUES (?, ?, ?)",
                params![id, i as i64, t],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn set_first_page(&self, id: i64, n: i64) -> anyhow::Result<bool> {
        Ok(self
            .c()
            .execute("UPDATE documents SET first_page = ? WHERE id = ?", [n, id])?
            > 0)
    }

    pub fn delete_document(&self, id: i64) -> anyhow::Result<bool> {
        Ok(self
            .c()
            .execute("DELETE FROM documents WHERE id = ?", [id])?
            > 0)
    }

    pub fn pages(&self, document: i64, from: i64, to: i64) -> anyhow::Result<Vec<Page>> {
        let c = self.c();
        let mut s = c.prepare(
            "SELECT p.idx + d.first_page AS n, p.text FROM pages p JOIN documents d ON d.id = p.document_id
             WHERE d.id = ?1 AND n BETWEEN ?2 AND ?3 ORDER BY n",
        )?;
        Ok(s.query_map([document, from, to], |r| {
            Ok(Page {
                number: r.get(0)?,
                text: r.get(1)?,
            })
        })?
        .collect::<Result<_, _>>()?)
    }

    pub fn search(&self, project: i64, query: &str) -> anyhow::Result<Vec<Hit>> {
        // Quote each word, so nothing in the query is read as search syntax.
        let words: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .take(20)
            .map(|w| format!("\"{w}\""))
            .collect();
        if words.is_empty() {
            return Ok(vec![]);
        }
        let c = self.c();
        let mut s = c.prepare(
            "SELECT d.id, p.idx + d.first_page, snippet(pages_fts, 0, '', '', ' ... ', 40)
             FROM pages_fts JOIN pages p ON p.id = pages_fts.rowid JOIN documents d ON d.id = p.document_id
             WHERE pages_fts MATCH ?1 AND d.project_id = ?2 ORDER BY rank LIMIT 12",
        )?;
        // Every word first, then any word.
        for joiner in [" ", " OR "] {
            let hits: Vec<Hit> = s
                .query_map(params![words.join(joiner), project], |r| {
                    Ok(Hit {
                        document_id: r.get(0)?,
                        page: r.get(1)?,
                        snippet: r.get(2)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
            if !hits.is_empty() {
                return Ok(hits);
            }
        }
        Ok(vec![])
    }

    pub fn runs(&self, project: i64) -> anyhow::Result<Vec<Run>> {
        let c = self.c();
        let mut s = c.prepare(&format!("{RUN} WHERE project_id = ? ORDER BY id"))?;
        Ok(s.query_map([project], run_row)?.collect::<Result<_, _>>()?)
    }

    pub fn run(&self, id: i64) -> anyhow::Result<Option<Run>> {
        Ok(self
            .c()
            .query_row(&format!("{RUN} WHERE id = ?"), [id], run_row)
            .optional()?)
    }

    pub fn add_run(
        &self,
        project: i64,
        question: &str,
        workflow: Option<&str>,
        model: &str,
    ) -> anyhow::Result<i64> {
        let c = self.c();
        c.execute(
            "INSERT INTO runs (project_id, question, workflow, model, status) VALUES (?, ?, ?, ?, 'running')",
            params![project, question, workflow, model],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn finish_run(&self, id: i64, status: &str, events: &str) -> anyhow::Result<()> {
        self.c().execute(
            "UPDATE runs SET status = ?, events = ? WHERE id = ?",
            params![status, events, id],
        )?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(self
            .c()
            .query_row("SELECT value FROM settings WHERE key = ?", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.c().execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = ?2",
            [key, value],
        )?;
        Ok(())
    }
}

/// The agent's view: one project and nothing else.
pub struct ProjectLibrary {
    pub db: std::sync::Arc<Db>,
    pub project: i64,
}

impl Library for ProjectLibrary {
    fn documents(&self) -> anyhow::Result<Vec<DocInfo>> {
        self.db.documents(self.project)
    }
    fn pages(&self, id: i64, from: i64, to: i64) -> anyhow::Result<Vec<Page>> {
        anyhow::ensure!(
            self.documents()?.iter().any(|d| d.id == id),
            "document {id} is not in this project"
        );
        self.db.pages(id, from, to)
    }
    fn search(&self, query: &str) -> anyhow::Result<Vec<Hit>> {
        self.db.search(self.project, query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_stays_in_its_project_and_uses_printed_pages() {
        let dir = tempfile::tempdir().unwrap();
        let db = std::sync::Arc::new(Db::open(&dir.path().join("t.db")).unwrap());
        let (a, b) = (db.add_project("a").unwrap(), db.add_project("b").unwrap());
        let d = db
            .add_document(a, "one", &["nothing".into(), "The release is void.".into()])
            .unwrap();
        let other = db
            .add_document(b, "two", &["Another release.".into()])
            .unwrap();
        db.set_first_page(d, 766).unwrap();
        let hits = db.search(a, "releases \"AND (").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].document_id, hits[0].page), (d, 767));
        let lib = ProjectLibrary {
            db: db.clone(),
            project: a,
        };
        assert!(lib.pages(other, 1, 1).is_err());
        db.delete_project(a).unwrap();
        assert!(db.search(a, "release").unwrap().is_empty());
        assert!(db.document(d).unwrap().is_none());
    }
}
