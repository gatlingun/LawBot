//! Runs in progress. Events are kept in memory while a run is live, so a page
//! reload picks up where it left off, and saved to the database at the end.
use crate::Shared;
use crate::db::ProjectLibrary;
use engine::agent::{self, Agent, Event, Limits, Turn};
use engine::gemini::{Gemini, Notice};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub struct Live {
    pub project: i64,
    pub events: Mutex<Vec<Event>>,
    /// Number of events so far, and whether the run is over.
    pub progress: watch::Sender<(usize, bool)>,
    pub cancel: CancellationToken,
}

impl Live {
    fn push(&self, e: Event) {
        let mut ev = self.events.lock().unwrap();
        ev.push(e);
        self.progress.send_modify(|p| p.0 = ev.len());
    }
}

#[derive(Default)]
pub struct Runs(Mutex<HashMap<i64, Arc<Live>>>);

impl Runs {
    pub fn get(&self, id: i64) -> Option<Arc<Live>> {
        self.0.lock().unwrap().get(&id).cloned()
    }
    pub fn busy(&self, project: i64) -> bool {
        self.0
            .lock()
            .unwrap()
            .values()
            .any(|l| l.project == project)
    }
    pub fn stop_project(&self, project: i64) {
        self.0
            .lock()
            .unwrap()
            .values()
            .filter(|l| l.project == project)
            .for_each(|l| l.cancel.cancel());
    }
}

/// Earlier answers in the project, newest kept.
fn history(app: &Shared, project: i64) -> anyhow::Result<Vec<Turn>> {
    let mut turns = vec![];
    for r in app.db.runs(project)?.into_iter().rev() {
        if turns.len() == 6 {
            break;
        }
        let events: Vec<Event> = serde_json::from_value(r.events).unwrap_or_default();
        if let Some(Event::Answer { answer }) = events.into_iter().next_back() {
            turns.push(Turn {
                question: r.question,
                answer: agent::to_text(&answer),
            });
        }
    }
    turns.reverse();
    Ok(turns)
}

pub struct Start {
    pub project: i64,
    pub question: String,
    pub workflow: Option<String>,
    pub key: String,
    pub model: String,
    pub checker: String,
}

pub fn start(app: &Shared, s: Start) -> anyhow::Result<i64> {
    let turns = history(app, s.project)?;
    let id = app
        .db
        .add_run(s.project, &s.question, s.workflow.as_deref(), &s.model)?;
    let live = Arc::new(Live {
        project: s.project,
        events: Default::default(),
        progress: watch::channel((0, false)).0,
        cancel: CancellationToken::new(),
    });
    app.runs.0.lock().unwrap().insert(id, live.clone());
    let app = app.clone();
    tokio::spawn(async move {
        let work = {
            let (app, live) = (app.clone(), live.clone());
            async move {
                let notice: Notice = {
                    let live = live.clone();
                    Arc::new(move |text| {
                        live.push(Event::Step {
                            kind: "wait".into(),
                            text,
                        })
                    })
                };
                let model = Gemini::new(&s.key, &s.model, &app.base_url).on_wait(notice.clone());
                let checker = Gemini::new(&s.key, &s.checker, &app.base_url).on_wait(notice);
                let library = ProjectLibrary {
                    db: app.db.clone(),
                    project: s.project,
                };
                let emit = |e| live.push(e);
                let prompt = s
                    .workflow
                    .and_then(|w| app.pack.workflows.iter().find(|x| x.id == w))
                    .map(|w| w.prompt.as_str());
                Agent {
                    model: &model,
                    checker: &checker,
                    library: &library,
                    pack: &app.pack,
                    limits: Limits::default(),
                    emit: &emit,
                }
                .run(&s.question, prompt, &turns)
                .await
            }
        };
        // Its own task, so a bug in a run becomes a failed run.
        let mut task = tokio::spawn(work);
        let (status, last) = tokio::select! {
            r = &mut task => match r {
                Ok(Ok(answer)) => ("done", Event::Answer { answer }),
                Ok(Err(e)) => ("failed", Event::Failed { message: e.to_string() }),
                Err(e) => {
                    tracing::error!("run {id} crashed: {e}");
                    ("failed", Event::Failed { message: "Something broke during this run. The log has details.".into() })
                }
            },
            _ = live.cancel.cancelled() => {
                task.abort();
                ("stopped", Event::Stopped)
            }
        };
        live.push(last);
        let saved = serde_json::to_string(&*live.events.lock().unwrap()).expect("events serialize");
        if let Err(e) = app.db.finish_run(id, status, &saved) {
            tracing::error!("saving run {id} failed: {e:#}");
        }
        app.runs.0.lock().unwrap().remove(&id);
        live.progress.send_modify(|p| p.1 = true);
    });
    Ok(id)
}
