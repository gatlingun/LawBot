//! A domain pack is a folder of data: instructions and workflows, no code.
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct Workflow {
    pub id: String,
    pub title: String,
    pub hint: String,
    #[serde(skip)]
    pub prompt: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pack {
    pub id: String,
    pub title: String,
    #[serde(skip)]
    pub instructions: String,
    pub workflows: Vec<Workflow>,
}

#[derive(Deserialize)]
struct Manifest {
    id: String,
    title: String,
    instructions: String,
    #[serde(default)]
    workflows: Vec<WorkflowEntry>,
}

#[derive(Deserialize)]
struct WorkflowEntry {
    id: String,
    title: String,
    hint: String,
    prompt: String,
}

impl Pack {
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let read = |name: &str| {
            // Packs may come from strangers, so a pack can only read its own files.
            let p = Path::new(name);
            if p.components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                bail!("pack path {name:?} must stay inside the pack");
            }
            std::fs::read_to_string(dir.join(p))
                .with_context(|| format!("reading {name} in {}", dir.display()))
        };
        let m: Manifest = toml::from_str(&read("pack.toml")?).context("parsing pack.toml")?;
        Ok(Self {
            instructions: read(&m.instructions)?,
            id: m.id,
            title: m.title,
            workflows: m
                .workflows
                .into_iter()
                .map(|w| {
                    Ok(Workflow {
                        prompt: read(&w.prompt)?,
                        id: w.id,
                        title: w.title,
                        hint: w.hint,
                    })
                })
                .collect::<anyhow::Result<_>>()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn law_pack_loads() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/law");
        let p = Pack::load(&dir).unwrap();
        assert_eq!(p.id, "law");
        assert_eq!(p.workflows.len(), 3);
    }
}
