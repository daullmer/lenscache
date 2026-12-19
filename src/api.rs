use axum::{
    extract::State,
    http::StatusCode,
    response::{sse::Event, Sse},
    Json,
};
use serde::{Deserialize, Serialize};
use std::{convert::Infallible, time::Duration};
use tokio_stream::{wrappers::IntervalStream, StreamExt};
use tracing::{error, info};

use crate::{
    auth::valid_session,
    automount, db,
    imports::{run_import, source_preview, validate_folder, SourcePreview},
    reader,
    state::{db_error, jobs, App, Job},
};

pub(crate) async fn history(
    State(app): State<App>,
) -> Result<Json<Vec<Job>>, (StatusCode, String)> {
    let db = app
        .db
        .lock()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, db_error(e)))?;
    jobs(&db)
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
}

#[derive(Serialize)]
pub(crate) struct CardView {
    reader: reader::ReaderStatus,
    mount: Option<automount::CardState>,
}

pub(crate) async fn reader_status(
    State(app): State<App>,
) -> Result<Json<CardView>, (StatusCode, String)> {
    let reader = reader::status(app.reader_path.as_deref())
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    let mount = app.automount.as_deref().map(automount::read_state);
    Ok(Json(CardView { reader, mount }))
}

pub(crate) async fn preview_source(
    State(app): State<App>,
) -> Result<Json<SourcePreview>, (StatusCode, String)> {
    if let Some(dir) = &app.automount {
        automount::require_mounted(dir)
            .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error))?;
    }
    tokio::task::spawn_blocking(move || source_preview(&app.source))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map(Json)
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error))
}

pub(crate) async fn events(
    State(app): State<App>,
    headers: http::HeaderMap,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let interval = tokio::time::interval(Duration::from_secs(2));
    let session_app = app.clone();
    Sse::new(
        IntervalStream::new(interval)
            .take_while(move |_| valid_session(&session_app, &headers))
            .map(move |_| {
                let data = app
                    .db
                    .lock()
                    .map_err(db_error)
                    .and_then(|db| jobs(&db))
                    .and_then(|jobs| serde_json::to_string(&jobs).map_err(db_error));
                Ok(match data {
                    Ok(data) => Event::default().event("jobs").data(data),
                    Err(error) => Event::default().event("failure").data(error),
                })
            }),
    )
}

#[derive(Deserialize)]
pub(crate) struct ImportRequest {
    folder: String,
    #[serde(default)]
    heif_only: bool,
}

pub(crate) async fn start(
    State(app): State<App>,
    Json(input): Json<ImportRequest>,
) -> Result<StatusCode, (StatusCode, String)> {
    validate_folder(&input.folder).map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    let card_seq = match &app.automount {
        Some(dir) => {
            Some(automount::require_mounted(dir).map_err(|error| (StatusCode::CONFLICT, error))?)
        }
        None => None,
    };
    let id = {
        let db = app
            .db
            .lock()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, db_error(e)))?;
        let active =
            db::active(&db).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, db_error(e)))?;
        if active {
            return Err((StatusCode::CONFLICT, "An import is already running".into()));
        }
        db::insert(&db, &input.folder)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, db_error(e)))?
    };
    info!(import_id = id, folder = %input.folder, heif_only = input.heif_only, "Import started");
    tokio::task::spawn_blocking(move || {
        let result = run_import(&app, id, &input.folder, input.heif_only);
        let (status, error) = match result {
            Ok(()) => {
                info!(import_id = id, "Import completed");
                ("completed", String::new())
            }
            Err(error) => {
                error!(import_id = id, %error, "Import failed");
                ("failed", error)
            }
        };
        let recorded = match app.db.lock() {
            Ok(db) => match db::finish(&db, id, status, &error) {
                Ok(()) => true,
                Err(error) => {
                    error!(import_id = id, %error, "Failed to record import result");
                    false
                }
            },
            Err(error) => {
                error!(import_id = id, %error, "Failed to lock job database");
                false
            }
        };
        // Unmount only after a fully verified import whose result is recorded.
        if let (Some(dir), Some(seq), "completed", true) =
            (&app.automount, card_seq, status, recorded)
        {
            match automount::request_release(dir, seq) {
                Ok(()) => info!(import_id = id, "Requested card unmount"),
                Err(error) => error!(import_id = id, %error, "Cannot request card unmount"),
            }
        }
    });
    Ok(StatusCode::ACCEPTED)
}
