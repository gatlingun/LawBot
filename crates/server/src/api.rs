use crate::runs::{self, Start};
use crate::{Shared, guard, ingest};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::response::sse::{Event as Sse, KeepAlive, Sse as SseBody};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router, middleware};
use engine::agent::{Event, to_text};
use engine::gemini::Gemini;
use engine::model::ModelError;
use futures::Stream;
use serde::Deserialize;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::time::Instant;
use tower_http::services::ServeDir;

// Only models with a free tier: https://ai.google.dev/gemini-api/docs/pricing
const MODELS: [(&str, &str); 4] = [
    ("gemini-helium", "Gemini Helium"),
    ("gemini-4-hydrogen", "Gemini 4 Hydrogen"),
    ("gemini-3.8-flash", "Gemini 3.8 Flash"),
    ("gemini-3.6-flash", "Gemini 3.6 Flash"),
];
/// Never one of the models above, so nothing checks its own work and the
/// checks have a quota of their own.
const CHECKER: &str = "gemini-3.5-flash-lite";
const MAX_UPLOAD: usize = 60 * 1024 * 1024;

pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}
impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        tracing::error!("{e:#}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something went wrong. The log has details.".into(),
        )
    }
}
fn bad(m: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, m.into())
}
fn missing(what: &str) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, format!("That {what} doesn't exist."))
}
type Res<T = Value> = Result<Json<T>, ApiError>;

pub fn router(app: Shared, web: &str) -> Router {
    let api = Router::new()
        .route("/state", get(state))
        .route("/key", put(set_key).delete(clear_key))
        .route("/model", put(set_model))
        .route("/projects", get(projects).post(add_project))
        .route("/projects/{id}", get(project).delete(delete_project))
        .route(
            "/projects/{id}/documents",
            post(upload).layer(DefaultBodyLimit::max(MAX_UPLOAD)),
        )
        .route("/projects/{id}/runs", post(start_run))
        .route(
            "/documents/{id}",
            get(document).patch(renumber).delete(delete_document),
        )
        .route("/runs/{id}/events", get(events))
        .route("/runs/{id}/stop", post(stop))
        .route("/runs/{id}/export", get(export))
        .fallback(|| async { missing("page") });
    Router::new()
        .nest("/api", api)
        .fallback_service(ServeDir::new(web))
        .layer(middleware::from_fn(guard::guard))
        // Outermost, so requests the guard turns away are logged too.
        .layer(middleware::from_fn(log_request))
        .with_state(app)
}

/// Logs the path without its query, which can hold a file name.
async fn log_request(req: Request, next: middleware::Next) -> Response {
    let (method, path) = (req.method().clone(), req.uri().path().to_string());
    let began = Instant::now();
    let res = next.run(req).await;
    let status = res.status();
    let ms = began.elapsed().as_millis() as u64;
    if status.is_client_error() || status.is_server_error() {
        tracing::warn!(%method, path, status = status.as_u16(), ms, "request failed");
    } else if method == axum::http::Method::GET {
        tracing::debug!(%method, path, status = status.as_u16(), ms, "request");
    } else {
        tracing::info!(%method, path, status = status.as_u16(), ms, "request");
    }
    res
}

fn key_path(app: &Shared) -> std::path::PathBuf {
    app.data.join("gemini-key")
}

fn key(app: &Shared) -> Option<String> {
    app.env_key.clone().or_else(|| {
        std::fs::read_to_string(key_path(app))
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
    })
}

fn model(app: &Shared) -> anyhow::Result<String> {
    Ok(app
        .db
        .setting("model")?
        .filter(|m| MODELS.iter().any(|(id, _)| id == m))
        .unwrap_or_else(|| MODELS[0].0.into()))
}

/// The key itself is never sent to the browser.
async fn state(State(app): State<Shared>) -> Res {
    Ok(Json(json!({
        "key": if app.env_key.is_some() { "env" } else if key(&app).is_some() { "saved" } else { "none" },
        "model": model(&app)?,
        "models": MODELS.map(|(id, name)| json!({"id": id, "name": name})),
        "checker": CHECKER,
        "pack": app.pack,
    })))
}

#[derive(Deserialize)]
struct KeyBody {
    key: String,
}

async fn set_key(State(app): State<Shared>, Json(b): Json<KeyBody>) -> Res {
    if app.env_key.is_some() {
        return Err(bad("The key is set by GEMINI_API_KEY. Change it there."));
    }
    let k = b.key.trim();
    if k.is_empty() || !k.chars().all(|c| c.is_ascii_graphic()) {
        return Err(bad("That doesn't look like an API key."));
    }
    Gemini::new(k, MODELS[0].0, &app.base_url)
        .check_key()
        .await
        .map_err(|e| {
            bad(match e {
                ModelError::BadKey => "Google didn't accept that key.".to_string(),
                e => e.to_string(),
            })
        })?;
    write_private(&key_path(&app), k).map_err(anyhow::Error::from)?;
    tracing::info!("API key saved");
    Ok(Json(json!({})))
}

fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    // Remove first, so an old file's looser permissions don't carry over.
    let _ = std::fs::remove_file(path);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)?.write_all(text.as_bytes())
}

async fn clear_key(State(app): State<Shared>) -> Res {
    match std::fs::remove_file(key_path(&app)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(anyhow::Error::from(e).into()),
        _ => Ok(Json(json!({}))),
    }
}

#[derive(Deserialize)]
struct ModelBody {
    model: String,
}

async fn set_model(State(app): State<Shared>, Json(b): Json<ModelBody>) -> Res {
    if !MODELS.iter().any(|(id, _)| *id == b.model) {
        return Err(bad("That model isn't available."));
    }
    app.db.set_setting("model", &b.model)?;
    tracing::info!(model = %b.model, "model changed");
    Ok(Json(json!({})))
}

async fn projects(State(app): State<Shared>) -> Res {
    Ok(Json(json!(app.db.projects()?)))
}

#[derive(Deserialize)]
struct NameBody {
    name: String,
}

async fn add_project(State(app): State<Shared>, Json(b): Json<NameBody>) -> Res {
    let name = b.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(bad("Give the project a name of up to 200 characters."));
    }
    Ok(Json(json!({"id": app.db.add_project(name)?})))
}

async fn project(State(app): State<Shared>, Path(id): Path<i64>) -> Res {
    let p = app.db.project(id)?.ok_or_else(|| missing("project"))?;
    Ok(Json(
        json!({"id": p.id, "name": p.name, "documents": app.db.documents(id)?, "runs": app.db.runs(id)?}),
    ))
}

async fn delete_project(State(app): State<Shared>, Path(id): Path<i64>) -> Res {
    app.runs.stop_project(id);
    if app.db.delete_project(id)? {
        Ok(Json(json!({})))
    } else {
        Err(missing("project"))
    }
}

#[derive(Deserialize)]
struct UploadQuery {
    name: String,
}

async fn upload(
    State(app): State<Shared>,
    Path(id): Path<i64>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> Res {
    app.db.project(id)?.ok_or_else(|| missing("project"))?;
    let name: String = q
        .name
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    let file = name.clone();
    let (bytes, began) = (body.len(), Instant::now());
    let pages = tokio::task::spawn_blocking(move || ingest::pages(&file, body.to_vec()))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(|e| {
            tracing::warn!(project = id, bytes, "import failed: {e}");
            bad(e)
        })?;
    let blank = pages.iter().filter(|p| p.trim().is_empty()).count();
    let doc = app.db.add_document(id, &name, &pages)?;
    tracing::info!(
        project = id,
        document = doc,
        bytes,
        pages = pages.len(),
        blank,
        ms = began.elapsed().as_millis() as u64,
        "document imported"
    );
    Ok(Json(json!({"id": doc, "blank_pages": blank})))
}

async fn document(State(app): State<Shared>, Path(id): Path<i64>) -> Res {
    let d = app.db.document(id)?.ok_or_else(|| missing("document"))?;
    let pages = app
        .db
        .pages(id, d.first_page, d.first_page + d.page_count)?;
    Ok(Json(
        json!({"id": d.id, "name": d.name, "first_page": d.first_page, "pages": pages}),
    ))
}

#[derive(Deserialize)]
struct Renumber {
    first_page: i64,
}

async fn renumber(State(app): State<Shared>, Path(id): Path<i64>, Json(b): Json<Renumber>) -> Res {
    if !(0..=100_000).contains(&b.first_page) {
        return Err(bad("Use a page number from 0 to 100,000."));
    }
    if app.db.set_first_page(id, b.first_page)? {
        Ok(Json(json!({})))
    } else {
        Err(missing("document"))
    }
}

async fn delete_document(State(app): State<Shared>, Path(id): Path<i64>) -> Res {
    if app.db.delete_document(id)? {
        Ok(Json(json!({})))
    } else {
        Err(missing("document"))
    }
}

#[derive(Deserialize)]
struct RunBody {
    question: String,
    workflow: Option<String>,
}

async fn start_run(State(app): State<Shared>, Path(id): Path<i64>, Json(b): Json<RunBody>) -> Res {
    app.db.project(id)?.ok_or_else(|| missing("project"))?;
    let workflow = match b.workflow {
        Some(w) => Some(
            app.pack
                .workflows
                .iter()
                .find(|x| x.id == w)
                .ok_or_else(|| missing("workflow"))?,
        ),
        None => None,
    };
    let mut question = b.question.trim().to_string();
    if question.is_empty() {
        question = workflow
            .ok_or_else(|| bad("Type a question first."))?
            .title
            .clone();
    }
    let key = key(&app).ok_or_else(|| bad("Add your Gemini API key in Settings first."))?;
    if app.runs.busy(id) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "This project already has a run going. Stop it or let it finish.".into(),
        ));
    }
    let start = Start {
        project: id,
        question,
        workflow: workflow.map(|w| w.id.clone()),
        key,
        model: model(&app)?,
        checker: CHECKER.into(),
    };
    Ok(Json(json!({"id": runs::start(&app, start)?})))
}

async fn stop(State(app): State<Shared>, Path(id): Path<i64>) -> Res {
    if let Some(l) = app.runs.get(id) {
        l.cancel.cancel();
    }
    Ok(Json(json!({})))
}

type Following = (
    std::sync::Arc<runs::Live>,
    tokio::sync::watch::Receiver<(usize, bool)>,
);

/// Every event so far, then new ones as they happen, then "end".
async fn events(
    State(app): State<Shared>,
    Path(id): Path<i64>,
) -> Result<SseBody<impl Stream<Item = Result<Sse, Infallible>>>, ApiError> {
    let live = app.runs.get(id);
    let saved: Vec<Event> = if live.is_none() {
        let run = app.db.run(id)?.ok_or_else(|| missing("run"))?;
        serde_json::from_value(run.events).unwrap_or_default()
    } else {
        vec![]
    };
    struct S {
        live: Option<Following>,
        saved: std::vec::IntoIter<Event>,
        next: usize,
        ended: bool,
    }
    let live = live.map(|l| {
        let rx = l.progress.subscribe();
        (l, rx)
    });
    let stream = futures::stream::unfold(
        S {
            live,
            saved: saved.into_iter(),
            next: 0,
            ended: false,
        },
        |mut s| async move {
            if s.ended {
                return None;
            }
            let event = match &mut s.live {
                None => s.saved.next(),
                Some((live, rx)) => loop {
                    let e = live.events.lock().unwrap().get(s.next).cloned();
                    if e.is_some() {
                        s.next += 1;
                        break e;
                    }
                    if rx.borrow_and_update().1 {
                        break None;
                    }
                    if rx.changed().await.is_err() {
                        break None;
                    }
                },
            };
            let sse = match event {
                Some(e) => {
                    Sse::default().data(serde_json::to_string(&e).expect("event serializes"))
                }
                None => {
                    s.ended = true;
                    // Browsers drop an event that has no data.
                    Sse::default().event("end").data("end")
                }
            };
            Some((Ok(sse), s))
        },
    );
    Ok(SseBody::new(stream).keep_alive(KeepAlive::default()))
}

async fn export(State(app): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let run = app.db.run(id)?.ok_or_else(|| missing("run"))?;
    let events: Vec<Event> = serde_json::from_value(run.events).unwrap_or_default();
    let Some(Event::Answer { answer }) = events.into_iter().next_back() else {
        return Err(bad("That run has no answer to export."));
    };
    let mut md = format!("# {}\n\n{}\n\n## Sources\n", run.question, to_text(&answer));
    if !answer.summary_ok {
        md = md.replacen(
            &answer.summary,
            &format!("{} [UNVERIFIED]", answer.summary),
            1,
        );
    }
    for c in &answer.claims {
        for e in &c.evidence {
            let mark = if e.found { "" } else { " [QUOTE NOT FOUND]" };
            md += &format!(
                "\n- {}, pg {}: \"{}\"{mark}",
                e.document,
                e.page,
                e.quote.trim()
            );
        }
    }
    md.push('\n');
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "text/markdown; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"answer-{id}.md\""),
            ),
        ],
        md,
    )
        .into_response())
}
