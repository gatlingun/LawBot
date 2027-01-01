mod api;
mod db;
mod guard;
mod ingest;
mod runs;

use anyhow::Context;
use std::path::PathBuf;
use std::sync::Arc;

pub struct App {
    pub db: Arc<db::Db>,
    pub pack: engine::pack::Pack,
    pub runs: runs::Runs,
    pub data: PathBuf,
    pub base_url: String,
    pub env_key: Option<String>,
}

pub type Shared = Arc<App>;

fn env(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.into())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,pdf_extract=error,lopdf=error".into()),
        )
        .init();
    let data = PathBuf::from(env("DATA_DIR", "data"));
    std::fs::create_dir_all(&data).with_context(|| format!("creating {}", data.display()))?;
    let app = Arc::new(App {
        db: Arc::new(db::Db::open(&data.join("lawbot.db"))?),
        pack: engine::pack::Pack::load(&PathBuf::from(env("PACK_DIR", "packs/law")))?,
        runs: Default::default(),
        data,
        base_url: env("GEMINI_BASE_URL", engine::gemini::DEFAULT_BASE_URL),
        env_key: Some(env("GEMINI_API_KEY", "")).filter(|k| !k.is_empty()),
    });
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        pack = %app.pack.id,
        workflows = app.pack.workflows.len(),
        data = %app.data.display(),
        key_from_env = app.env_key.is_some(),
        "starting"
    );
    let router = api::router(app, &env("WEB_DIR", "web/dist"));
    // Loopback unless told otherwise. The Docker image sets 0.0.0.0 inside the
    // container, and compose publishes the port on 127.0.0.1 only.
    let addr = format!("{}:{}", env("BIND", "127.0.0.1"), env("PORT", "4180"));
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("listening on {addr}"))?;
    tracing::info!("Open http://localhost:{}", listener.local_addr()?.port());
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let ctrl_c = tokio::signal::ctrl_c();
            #[cfg(unix)]
            {
                let mut term =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                        .expect("signal");
                tokio::select! { _ = ctrl_c => {}, _ = term.recv() => {} }
            }
            #[cfg(not(unix))]
            let _ = ctrl_c.await;
            tracing::info!("shutting down");
            // Open event streams would hold shutdown forever.
            tokio::spawn(async {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                std::process::exit(0);
            });
        })
        .await?;
    Ok(())
}
