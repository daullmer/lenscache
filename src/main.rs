#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{sse::Event, Html, IntoResponse, Response, Sse},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use imports::{run_import, source_preview, validate_folder, SourcePreview};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(any(test, target_os = "linux"))]
use std::fs;
use std::{
    collections::HashMap,
    convert::Infallible,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio_stream::{wrappers::IntervalStream, StreamExt};

mod automount;
mod db;
mod imports;
mod mounter;
mod reader;

#[derive(Clone)]
struct App {
    source: PathBuf,
    destination: PathBuf,
    password_hash: [u8; 32],
    db: Arc<Mutex<Connection>>,
    sessions: Arc<Mutex<HashMap<String, Instant>>>,
    login_attempts: Arc<Mutex<LoginAttempts>>,
    secure_cookie: bool,
    reader_path: Option<PathBuf>,
    automount: Option<PathBuf>,
}

#[derive(Default)]
struct LoginAttempts {
    failures: u32,
    blocked_until: Option<Instant>,
}

#[derive(Serialize)]
struct Job {
    id: i64,
    folder: String,
    status: String,
    total: i64,
    completed: i64,
    current: String,
    error: String,
    created: String,
}

fn db_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn jobs(db: &Connection) -> Result<Vec<Job>, String> {
    db::list(db).map_err(db_error)
}

async fn authenticate(State(app): State<App>, request: Request, next: Next) -> Response {
    if request.method() != http::Method::GET && request.method() != http::Method::HEAD {
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok());
        let origin = request
            .headers()
            .get(header::ORIGIN)
            .and_then(|h| h.to_str().ok());
        let same_origin = origin
            .and_then(|value| value.parse::<http::Uri>().ok())
            .filter(|uri| matches!(uri.scheme_str(), Some("https") | Some("http")))
            .and_then(|uri| uri.authority().map(|authority| authority.to_string()))
            .as_deref()
            == host;
        if host.is_none() || origin.is_none() || !same_origin {
            eprintln!("Rejected request: origin does not match host");
            return (StatusCode::FORBIDDEN, "Origin mismatch").into_response();
        }
    }
    let path = request.uri().path();
    let public = matches!(
        path,
        "/login" | "/login.js" | "/style.css" | "/logo.svg" | "/api/login"
    );
    if !public && !valid_session(&app, request.headers()) {
        if path == "/" {
            return axum::response::Redirect::to("/login").into_response();
        }
        return (StatusCode::UNAUTHORIZED, "Authentication required").into_response();
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'self'; frame-ancestors 'none'; base-uri 'none'"),
    );
    response
}

fn session_token(headers: &http::HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|part| {
            let (key, value) = part.trim().split_once('=')?;
            (key == "importer_session").then_some(value)
        })
}

fn valid_session(app: &App, headers: &http::HeaderMap) -> bool {
    let Some(token) = session_token(headers) else {
        return false;
    };
    match app.sessions.lock() {
        Ok(mut sessions) => {
            sessions.retain(|_, expiry| *expiry > Instant::now());
            sessions.contains_key(token)
        }
        Err(error) => {
            eprintln!("Failed to lock sessions: {error}");
            false
        }
    }
}

#[derive(Deserialize)]
struct LoginRequest {
    password: String,
}

async fn login(State(app): State<App>, Json(input): Json<LoginRequest>) -> Response {
    let mut attempts = match app.login_attempts.lock() {
        Ok(attempts) => attempts,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Login unavailable").into_response(),
    };
    if let Some(until) = attempts.blocked_until {
        if until > Instant::now() {
            eprintln!("Login rejected: temporarily rate limited");
            return (
                StatusCode::TOO_MANY_REQUESTS,
                "Too many attempts; try again in a minute",
            )
                .into_response();
        }
        *attempts = LoginAttempts::default();
    }
    let hash: [u8; 32] = Sha256::digest(input.password.as_bytes()).into();
    if !bool::from(hash.ct_eq(&app.password_hash)) {
        attempts.failures += 1;
        eprintln!("Login rejected: incorrect password");
        if attempts.failures >= 5 {
            attempts.blocked_until = Some(Instant::now() + Duration::from_secs(60));
        }
        return (StatusCode::UNAUTHORIZED, "Incorrect password").into_response();
    }
    *attempts = LoginAttempts::default();
    drop(attempts);
    let mut bytes = [0; 32];
    if getrandom::fill(&mut bytes).is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Cannot create session").into_response();
    }
    let token = URL_SAFE_NO_PAD.encode(bytes);
    let mut sessions = match app.sessions.lock() {
        Ok(sessions) => sessions,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Login unavailable").into_response(),
    };
    sessions.retain(|_, expiry| *expiry > Instant::now());
    if sessions.len() >= 128 {
        return (StatusCode::SERVICE_UNAVAILABLE, "Too many active sessions").into_response();
    }
    sessions.insert(
        token.clone(),
        Instant::now() + Duration::from_secs(12 * 60 * 60),
    );
    let secure = if app.secure_cookie { "; Secure" } else { "" };
    let cookie = format!(
        "importer_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200{secure}"
    );
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
}

async fn logout(State(app): State<App>, headers: http::HeaderMap) -> Response {
    if let Some(token) = session_token(&headers) {
        match app.sessions.lock() {
            Ok(mut sessions) => {
                sessions.remove(token);
            }
            Err(error) => {
                eprintln!("Failed to lock sessions: {error}");
                return (StatusCode::INTERNAL_SERVER_ERROR, "Logout failed").into_response();
            }
        }
    }
    (
        StatusCode::NO_CONTENT,
        [(
            header::SET_COOKIE,
            "importer_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
        )],
    )
        .into_response()
}

async fn login_page() -> Html<&'static str> {
    Html(include_str!("../web/login.html"))
}

async fn login_script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../web/login.ts"),
    )
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}

async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../web/app.ts"),
    )
}

async fn logo() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "image/svg+xml")],
        include_str!("../web/logo.svg"),
    )
}

async fn css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../web/style.css"),
    )
}

async fn history(State(app): State<App>) -> Result<Json<Vec<Job>>, (StatusCode, String)> {
    let db = app
        .db
        .lock()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, db_error(e)))?;
    jobs(&db)
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
}

#[derive(Serialize)]
struct CardView {
    reader: reader::ReaderStatus,
    mount: Option<automount::CardState>,
}

async fn reader_status(State(app): State<App>) -> Result<Json<CardView>, (StatusCode, String)> {
    let reader = reader::status(app.reader_path.as_deref())
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    let mount = app.automount.as_deref().map(automount::read_state);
    Ok(Json(CardView { reader, mount }))
}

async fn preview_source(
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

async fn events(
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
struct ImportRequest {
    folder: String,
    #[serde(default)]
    heif_only: bool,
}

async fn start(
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
    eprintln!(
        "Import {id}: started folder {:?} heif_only={}",
        input.folder, input.heif_only
    );
    tokio::task::spawn_blocking(move || {
        let result = run_import(&app, id, &input.folder, input.heif_only);
        let (status, error) = match result {
            Ok(()) => {
                eprintln!("Import {id}: completed");
                ("completed", String::new())
            }
            Err(error) => {
                eprintln!("Import {id}: failed: {error}");
                ("failed", error)
            }
        };
        let recorded = match app.db.lock() {
            Ok(db) => match db::finish(&db, id, status, &error) {
                Ok(()) => true,
                Err(error) => {
                    eprintln!("Import {id}: failed to record job result: {error}");
                    false
                }
            },
            Err(error) => {
                eprintln!("Failed to lock job database: {error}");
                false
            }
        };
        // Unmount only after a fully verified import whose result is recorded.
        if let (Some(dir), Some(seq), "completed", true) =
            (&app.automount, card_seq, status, recorded)
        {
            match automount::request_release(dir, seq) {
                Ok(()) => eprintln!("Import {id}: requested card unmount"),
                Err(error) => eprintln!("Import {id}: cannot request card unmount: {error}"),
            }
        }
    });
    Ok(StatusCode::ACCEPTED)
}

fn initialize(path: &Path) -> Result<Connection, String> {
    db::open(path).map_err(db_error)
}

fn router(app: App) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/login", get(login_page))
        .route("/login.js", get(login_script))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/app.js", get(script))
        .route("/style.css", get(css))
        .route("/logo.svg", get(logo))
        .route("/api/jobs", get(history))
        .route("/api/reader", get(reader_status))
        .route("/api/source-preview", get(preview_source))
        .route("/api/events", get(events))
        .route("/api/import", post(start))
        .layer(middleware::from_fn_with_state(app.clone(), authenticate))
        .with_state(app)
}

#[cfg(target_os = "linux")]
fn log_identity() {
    match fs::read_to_string("/proc/self/status") {
        Ok(status) => {
            for field in ["Uid:", "Gid:"] {
                match status.lines().find(|line| line.starts_with(field)) {
                    Some(line) => eprintln!("Process identity: {line}"),
                    None => eprintln!("Cannot determine process identity: {field} missing"),
                }
            }
        }
        Err(error) => eprintln!("Cannot inspect process identity: {error}"),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some("mount-helper") {
        return mounter::run().map_err(Into::into);
    }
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
    eprintln!(
        "Starting importer: source={source:?} destination={destination:?} database={database:?}"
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
        Ok(status) => eprintln!("Reader status: {status:?}"),
        Err(error) => eprintln!("Reader detection failed: {error}"),
    }
    let address = std::env::var("IMPORTER_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&address).await?;
    eprintln!("Listening on {address}");
    axum::serve(listener, router(app)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, App, i64) {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("card");
        let destination = dir.path().join("photos");
        fs::create_dir_all(source.join("DCIM/100FUJI")).unwrap();
        fs::create_dir(&destination).unwrap();
        let db = initialize(&dir.path().join("db.sqlite")).unwrap();
        let id = db::insert(&db, "test").unwrap();
        let app = App {
            source,
            destination,
            password_hash: [0; 32],
            db: Arc::new(Mutex::new(db)),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            login_attempts: Arc::new(Mutex::new(LoginAttempts::default())),
            secure_cookie: false,
            reader_path: None,
            automount: None,
        };
        (dir, app, id)
    }

    #[test]
    fn preview_shows_at_most_five_files_from_dcim() {
        let (_dir, app, _) = setup();
        let folder = app.source.join("DCIM/100FUJI");
        fs::write(folder.join("photo.HIF"), b"image").unwrap();
        fs::write(app.source.join("outside.jpg"), b"ignored").unwrap();
        let preview = source_preview(&app.source).unwrap();
        assert_eq!(preview.files, ["100FUJI/photo.HIF"]);
        assert!(!preview.more);
        assert_eq!(preview.counts.heif, 1);
        for i in 0..5 {
            fs::write(folder.join(format!("{i}.RAF")), b"image").unwrap();
        }
        let preview = source_preview(&app.source).unwrap();
        assert_eq!(preview.files.len(), 5);
        assert!(preview.more);
        assert_eq!(
            preview.counts,
            imports::Counts {
                heif: 1,
                raw: 5,
                other: 0
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn preview_rejects_linked_dcim_and_missing_source() {
        use std::os::unix::fs::symlink;
        let (dir, app, _) = setup();
        fs::remove_dir(app.source.join("DCIM/100FUJI")).unwrap();
        fs::remove_dir(app.source.join("DCIM")).unwrap();
        symlink(dir.path(), app.source.join("DCIM")).unwrap();
        assert!(source_preview(&app.source).is_err());
        assert!(source_preview(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn heif_only_imports_just_hif_files() {
        let (_dir, app, _) = setup();
        let card = app.source.join("DCIM/100FUJI");
        fs::write(card.join("DSCF0001.HIF"), b"h").unwrap();
        fs::write(card.join("DSCF0001.RAF"), b"r").unwrap();
        fs::write(card.join("movie.MOV"), b"m").unwrap();
        run_import(&app, 1, "heif", true).unwrap();
        let out = app.destination.join("heif");
        assert!(out.join("heic/DSCF0001.heic").exists());
        assert!(!out.join("raw").exists() && !out.join("other").exists());
        fs::remove_file(card.join("DSCF0001.HIF")).unwrap();
        let error = run_import(&app, 1, "none", true).unwrap_err();
        assert!(error.contains("no HIF"));
        assert!(!app.destination.join("none").exists());
    }

    #[test]
    fn duplicate_names_across_camera_folders_fail_before_copying() {
        let (_dir, app, _) = setup();
        fs::create_dir_all(app.source.join("DCIM/101FUJI")).unwrap();
        fs::write(app.source.join("DCIM/100FUJI/DSCF0001.RAF"), b"a").unwrap();
        fs::write(app.source.join("DCIM/101FUJI/DSCF0001.RAF"), b"b").unwrap();
        let error = run_import(&app, 1, "2026-12-17_Dup", false).unwrap_err();
        assert!(error.contains("nothing was copied"));
        assert!(!app.destination.join("2026-12-17_Dup").exists());
    }

    #[test]
    fn imports_recursive_dcim_and_fails_without_overwriting() {
        let (_dir, app, id) = setup();
        let source = app.source.join("DCIM/100FUJI/DSCF0001.RAF");
        fs::write(&source, b"raw").unwrap();
        fs::write(app.source.join("DCIM/100FUJI/DSCF0001.HIF"), b"hif").unwrap();
        fs::write(app.source.join("DCIM/100FUJI/DSCF0002.hIf"), b"hif2").unwrap();
        fs::write(app.source.join("DCIM/100FUJI/DSCF0002.raf"), b"raw2").unwrap();
        fs::write(app.source.join("DCIM/100FUJI/movie.MOV"), b"video").unwrap();
        fs::write(app.source.join("ignored"), b"ignored").unwrap();
        run_import(&app, id, "2026-12-17_Tolles_Event", false).unwrap();
        assert_eq!(
            fs::read(
                app.destination
                    .join("2026-12-17_Tolles_Event/raw/DSCF0001.RAF")
            )
            .unwrap(),
            b"raw"
        );
        assert_eq!(
            fs::read(
                app.destination
                    .join("2026-12-17_Tolles_Event/heic/DSCF0001.heic")
            )
            .unwrap(),
            b"hif"
        );
        assert_eq!(
            fs::read(
                app.destination
                    .join("2026-12-17_Tolles_Event/heic/DSCF0002.heic")
            )
            .unwrap(),
            b"hif2"
        );
        assert_eq!(
            fs::read(
                app.destination
                    .join("2026-12-17_Tolles_Event/raw/DSCF0002.raf")
            )
            .unwrap(),
            b"raw2"
        );
        assert_eq!(
            fs::read(
                app.destination
                    .join("2026-12-17_Tolles_Event/other/movie.MOV")
            )
            .unwrap(),
            b"video"
        );
        assert!(!app.destination.join("ignored").exists());
        fs::write(&source, b"changed").unwrap();
        assert!(run_import(&app, id, "2026-12-17_Tolles_Event", false).is_err());
        assert_eq!(
            fs::read(
                app.destination
                    .join("2026-12-17_Tolles_Event/raw/DSCF0001.RAF")
            )
            .unwrap(),
            b"raw"
        );
        assert_eq!(fs::read(source).unwrap(), b"changed");
    }

    #[test]
    fn restart_marks_running_job_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        let db = initialize(&path).unwrap();
        db::insert(&db, "test").unwrap();
        drop(db);
        let db = initialize(&path).unwrap();
        assert_eq!(jobs(&db).unwrap()[0].status, "interrupted");
    }

    #[test]
    fn rejects_unsafe_folder_names() {
        for folder in [
            "",
            ".",
            "..",
            "../photos",
            "/tmp",
            "folder\\other",
            "x\nother",
            "name.",
            ".hidden",
        ] {
            assert!(validate_folder(folder).is_err(), "{folder:?}");
        }
        assert!(validate_folder("2026-12-17_Tolles_Event").is_ok());
        assert!(validate_folder("2026-12-17_Schöne Fotos").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_source_and_destination_symlinks() {
        use std::os::unix::fs::symlink;
        let (dir, app, id) = setup();
        let external = dir.path().join("external");
        fs::create_dir(&external).unwrap();
        symlink(&external, app.source.join("DCIM/link")).unwrap();
        assert!(run_import(&app, id, "test", false).is_err());
        fs::remove_file(app.source.join("DCIM/link")).unwrap();
        fs::write(app.source.join("DCIM/100FUJI/photo.jpg"), b"photo").unwrap();
        symlink(&external, app.destination.join("test")).unwrap();
        assert!(run_import(&app, id, "test", false).is_err());
        assert_eq!(fs::read_dir(external).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn authentication_and_origin_are_required() {
        use axum::body::Body;
        use http::Request;
        use tower::ServiceExt;
        let (_dir, mut app, _) = setup();
        app.password_hash = Sha256::digest(b"strong-test-password").into();
        let service = router(app);
        let missing = Request::builder()
            .uri("/api/jobs")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            service.clone().oneshot(missing).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let missing = Request::builder()
            .uri("/api/source-preview")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            service.clone().oneshot(missing).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let cross_site = Request::builder()
            .method("POST")
            .uri("/api/import")
            .header("host", "nas.example")
            .header("origin", "https://evil.example")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"folder":"test"}"#))
            .unwrap();
        assert_eq!(
            service.clone().oneshot(cross_site).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let login = Request::builder()
            .method("POST")
            .uri("/api/login")
            .header("host", "nas.example")
            .header("origin", "https://nas.example")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"password":"strong-test-password"}"#))
            .unwrap();
        let response = service.clone().oneshot(login).await.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let valid = Request::builder()
            .uri("/api/jobs")
            .header("cookie", cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            service.clone().oneshot(valid).await.unwrap().status(),
            StatusCode::OK
        );
        let preview = Request::builder()
            .uri("/api/source-preview")
            .header("cookie", cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            service.clone().oneshot(preview).await.unwrap().status(),
            StatusCode::OK
        );
        let logout = Request::builder()
            .method("POST")
            .uri("/api/logout")
            .header("host", "nas.example")
            .header("origin", "https://nas.example")
            .header("cookie", cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            service.clone().oneshot(logout).await.unwrap().status(),
            StatusCode::NO_CONTENT
        );
        let revoked = Request::builder()
            .uri("/api/jobs")
            .header("cookie", cookie)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            service.oneshot(revoked).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn repeated_failed_logins_are_throttled() {
        use axum::body::Body;
        use http::Request;
        use tower::ServiceExt;
        let (_dir, mut app, _) = setup();
        app.password_hash = Sha256::digest(b"strong-test-password").into();
        let service = router(app);
        for attempt in 0..6 {
            let request = Request::builder()
                .method("POST")
                .uri("/api/login")
                .header("host", "nas.example")
                .header("origin", "https://nas.example")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"password":"wrong"}"#))
                .unwrap();
            let expected = if attempt < 5 {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::TOO_MANY_REQUESTS
            };
            assert_eq!(
                service.clone().oneshot(request).await.unwrap().status(),
                expected
            );
        }
    }

    #[tokio::test]
    async fn authenticated_import_runs_in_background() {
        use axum::body::Body;
        use http::Request;
        use tower::ServiceExt;
        let (_dir, mut app, id) = setup();
        db::finish(&app.db.lock().unwrap(), id, "failed", "").unwrap();
        app.password_hash = Sha256::digest(b"strong-test-password").into();
        fs::write(app.source.join("DCIM/100FUJI/picture.JPG"), b"image").unwrap();
        let service = router(app.clone());
        let login = Request::builder()
            .method("POST")
            .uri("/api/login")
            .header("host", "nas.example")
            .header("origin", "https://nas.example")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"password":"strong-test-password"}"#))
            .unwrap();
        let response = service.clone().oneshot(login).await.unwrap();
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let request = Request::builder()
            .method("POST")
            .uri("/api/import")
            .header("host", "nas.example")
            .header("origin", "https://nas.example")
            .header("cookie", cookie)
            .header("content-type", "application/json")
            .body(Body::from(r#"{"folder":"2026-12-17_Test"}"#))
            .unwrap();
        assert_eq!(
            service.oneshot(request).await.unwrap().status(),
            StatusCode::ACCEPTED
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let status = jobs(&app.db.lock().unwrap()).unwrap()[0].status.clone();
                if status != "running" {
                    assert_eq!(status, "completed");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            fs::read(app.destination.join("2026-12-17_Test/other/picture.JPG")).unwrap(),
            b"image"
        );
    }
}
