//! Runs in progress. Events are kept in memory while a run is live, so a page
//! reload picks up where it left off, and saved to the database at the end.
use crate::Shared;
use crate::db::ProjectLibrary;
use engine::agent::{self, Agent, Event, Limits, Turn};
use engine::gemini::{Gemini, Notice};
use engine::verify::Status;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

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
    // Everything logged during the run, in the engine too, carries these ids.
    let span = tracing::info_span!("run", id, project = s.project);
    let work_span = span.clone();
    let follow = async move {
        let began = Instant::now();
        tracing::info!(
            model = %s.model,
            checker = %s.checker,
            workflow = s.workflow.as_deref().unwrap_or("none"),
            earlier_answers = turns.len(),
            "run started"
        );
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
        let mut task = tokio::spawn(work.instrument(work_span));
        let (status, last) = tokio::select! {
            r = &mut task => match r {
                Ok(Ok(answer)) => ("done", Event::Answer { answer }),
                Ok(Err(e)) => ("failed", Event::Failed { message: e.to_string() }),
                Err(e) => {
                    tracing::error!("run crashed: {e}");
                    ("failed", Event::Failed { message: "Something broke during this run. The log has details.".into() })
                }
            },
            _ = live.cancel.cancelled() => {
                task.abort();
                ("stopped", Event::Stopped)
            }
        };
        log_end(&live, status, &last, began);
        live.push(last);
        let saved = serde_json::to_string(&*live.events.lock().unwrap()).expect("events serialize");
        if let Err(e) = app.db.finish_run(id, status, &saved) {
            tracing::error!("saving the run failed: {e:#}");
        }
        app.runs.0.lock().unwrap().remove(&id);
        live.progress.send_modify(|p| p.1 = true);
    };
    tokio::spawn(follow.instrument(span));
    Ok(id)
}

fn log_end(live: &Live, status: &str, last: &Event, began: Instant) {
    let ms = began.elapsed().as_millis() as u64;
    let tokens = live
        .events
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find_map(|e| match e {
            Event::Usage { total } => Some(*total),
            _ => None,
        })
        .unwrap_or(0);
    match last {
        Event::Answer { answer } => tracing::info!(
            status,
            ms,
            tokens,
            claims = answer.claims.len(),
            verified = answer
                .claims
                .iter()
                .filter(|c| c.status == Status::Verified)
                .count(),
            summary_ok = answer.summary_ok,
            "run finished"
        ),
        Event::Failed { message } => {
            tracing::warn!(status, ms, tokens, "run finished: {message}")
        }
        _ => tracing::info!(status, ms, tokens, "run finished"),
    }
}
