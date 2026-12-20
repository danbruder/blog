//! danbruder.com: one Rust binary. Server-rendered HTML for every public
//! (search-indexed) page, Elm for the admin and the arcade, the three.js
//! Sea as plain JS. Assets are embedded in release builds and read from
//! disk in debug, like jumpy and up.

mod admin;
mod analytics;
mod app;
mod assets;
mod content;
mod db;
mod digest;
mod feeds;
mod games;
mod geo;
mod import;
mod mcp;
mod presence;
mod sea;
mod util;
mod web;
#[cfg(test)]
mod web_tests;

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();
    let cfg = app::Config::from_env()?;
    let app_db = db::Db::open(&cfg.database_path, db::APP_MIGRATIONS)?;
    let analytics_db = db::Db::open(&cfg.analytics_db_path, db::ANALYTICS_MIGRATIONS)?;

    // Bring the old DuckDB analytics over before taking any new events, so
    // history and new rows never interleave. A failed import changes
    // nothing: it's reported on the admin analytics page and retried on
    // the next start, and the site serves either way.
    let import_error = {
        let (db, source, bin) = (analytics_db.clone(), cfg.duckdb_source.clone(), cfg.duckdb_bin.clone());
        let outcome = tokio::task::spawn_blocking(move || import::run(&db, Path::new(&source), &bin, &std::env::temp_dir())).await?;
        match outcome {
            Ok(o) => {
                tracing::info!(outcome = ?o, "duckdb import");
                None
            }
            Err(e) => {
                let msg = format!("{e:#}");
                tracing::error!(error = %msg, "duckdb import failed; will retry on next start");
                Some(msg)
            }
        }
    };

    let (analytics, writer) = analytics::Analytics::start(analytics_db);
    let app = app::App::new(cfg.clone(), app_db, analytics);
    *app.import_error.lock().unwrap() = import_error;

    let sweeper = app.presence.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(5));
        loop {
            every.tick().await;
            sweeper.sweep();
        }
    });
    // The shadow copy must never send the real digest a second time.
    if !cfg.noindex {
        tokio::spawn(digest::run(app.clone()));
    }

    let addr = format!("0.0.0.0:{}", cfg.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(%addr, db = %cfg.database_path, analytics = %cfg.analytics_db_path, build = assets::BUILD, "blog is listening");
    let flusher = app.analytics.clone();
    axum::serve(listener, web::router(app).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown())
        .await?;
    // Deploys stop this container: write what's buffered before exiting.
    flusher.flush().await;
    drop(flusher);
    let _ = tokio::time::timeout(Duration::from_secs(5), writer).await;
    tracing::info!("analytics flushed; bye");
    Ok(())
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("shutting down");
}
