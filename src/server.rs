use axum::{
    middleware,
    routing::{get, post},
    Router,
};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
#[cfg(target_os = "linux")]
use std::fs;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
#[cfg(target_os = "linux")]
use tracing::error;
use tracing::{info, warn};

use crate::{
    api, assets, auth, db, reader,
    state::{db_error, App, LoginAttempts},
};

pub(crate) fn initialize(path: &Path) -> Result<Connection, String> {
    db::open(path).map_err(db_error)
}

pub(crate) fn router(app: App) -> Router {
    Router::new()
        .route("/", get(assets::index))
        .route("/login", get(assets::login_page))
        .route("/login.js", get(assets::login_script))
        .route("/api/login", post(auth::login))
        .route("/api/logout", post(auth::logout))
        .route("/app.js", get(assets::script))
        .route("/style.css", get(assets::css))
        .route("/logo.svg", get(assets::logo))
        .route("/api/jobs", get(api::history))
        .route("/api/reader", get(api::reader_status))
        .route("/api/source-preview", get(api::preview_source))
        .route("/api/events", get(api::events))
        .route("/api/import", post(api::start))
        .layer(middleware::from_fn_with_state(
            app.clone(),
            auth::authenticate,
        ))
        .with_state(app)
}

#[cfg(target_os = "linux")]
fn log_identity() {
    match fs::read_to_string("/proc/self/status") {
        Ok(status) => {
            for field in ["Uid:", "Gid:"] {
                match status.lines().find(|line| line.starts_with(field)) {
                    Some(line) => info!(identity = %line, "Process identity"),
                    None => warn!(field, "Cannot determine process identity"),
                }
            }
        }
        Err(error) => error!(%error, "Cannot inspect process identity"),
    }
}

pub(crate) async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let password = std::env::var("IMPORTER_PASSWORD")?;
    if password.chars().count() < 16 {
        return Err("IMPORTER_PASSWORD must contain at least 16 characters".into());
    }
    let source = PathBuf::from(std::env::var("IMPORTER_SOURCE").unwrap_or_else(|_| "/card".into()));
    let destination =
        PathBuf::from(std::env::var("IMPORTER_DESTINATION").unwrap_or_else(|_| "/photos".into()));
    let database = PathBuf::from(
        std::env::var("IMPORTER_DATABASE").unwrap_or_else(|_| "/data/importer.sqlite".into()),
    );
    info!(
        source = %source.display(),
        destination = %destination.display(),
        database = %database.display(),
        "Starting importer"
    );
    #[cfg(target_os = "linux")]
    log_identity();
    let db = initialize(&database).map_err(|error| {
        std::io::Error::other(format!("Cannot open database {database:?}: {error}"))
    })?;
    let app = App {
        source,
        destination,
        password_hash: Sha256::digest(password.as_bytes()).into(),
        db: Arc::new(Mutex::new(db)),
        sessions: Arc::new(Mutex::new(HashMap::new())),
        login_attempts: Arc::new(Mutex::new(LoginAttempts::default())),
        secure_cookie: std::env::var("IMPORTER_INSECURE_COOKIES").as_deref() != Ok("1"),
        reader_path: std::env::var_os("IMPORTER_READER_SYSFS")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
        automount: (std::env::var("IMPORTER_AUTOMOUNT").as_deref() == Ok("1")).then(|| {
            PathBuf::from(
                std::env::var("IMPORTER_STATE_DIR").unwrap_or_else(|_| "/run/importer".into()),
            )
        }),
    };
    match reader::status(app.reader_path.as_deref()) {
        Ok(status) => info!(?status, "Reader status"),
        Err(error) => warn!(%error, "Reader detection failed"),
    }
    let address = std::env::var("IMPORTER_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&address).await?;
    info!(%address, "Listening");
    axum::serve(listener, router(app)).await?;
    Ok(())
}
