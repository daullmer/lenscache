use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{sse::Event, Html, IntoResponse, Response, Sse},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use fuji_sd_nas_importer::copy_verified;
use rusqlite::{params, Connection};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio_stream::{wrappers::IntervalStream, StreamExt};
use walkdir::WalkDir;

#[derive(Clone)]
struct App {
    source: PathBuf,
    destination: PathBuf,
    password_hash: [u8; 32],
    db: Arc<Mutex<Connection>>,
}

#[derive(Serialize)]
struct Job {
    id: i64,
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
    let mut statement = db.prepare("SELECT id, status, total, completed, current, error, created FROM jobs ORDER BY id DESC LIMIT 50").map_err(db_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok(Job {
                id: row.get(0)?,
                status: row.get(1)?,
                total: row.get(2)?,
                completed: row.get(3)?,
                current: row.get(4)?,
                error: row.get(5)?,
                created: row.get(6)?,
            })
        })
        .map_err(db_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
}

async fn authenticate(State(app): State<App>, request: Request, next: Next) -> Response {
    let valid = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Basic "))
        .and_then(|value| STANDARD.decode(value).ok())
        .and_then(|decoded| String::from_utf8(decoded).ok())
        .and_then(|decoded| {
            decoded
                .split_once(':')
                .map(|(a, b)| (a.to_owned(), b.to_owned()))
        })
        .is_some_and(|(user, password)| {
            let hash: [u8; 32] = Sha256::digest(password.as_bytes()).into();
            user == "admin" && bool::from(hash.ct_eq(&app.password_hash))
        });
    if !valid {
        return (
            StatusCode::UNAUTHORIZED,
            [(
                header::WWW_AUTHENTICATE,
                "Basic realm=\"Fuji importer\", charset=\"UTF-8\"",
            )],
            "Authentication required",
        )
            .into_response();
    }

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
            return (StatusCode::FORBIDDEN, "Origin mismatch").into_response();
        }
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

async fn index() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}

async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../web/app.ts"),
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

async fn events(
    State(app): State<App>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let interval = tokio::time::interval(Duration::from_secs(2));
    Sse::new(IntervalStream::new(interval).map(move |_| {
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
    }))
}

async fn start(State(app): State<App>) -> Result<StatusCode, (StatusCode, String)> {
    let id = {
        let db = app
            .db
            .lock()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, db_error(e)))?;
        let active: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM jobs WHERE status = 'running')",
                [],
                |row| row.get(0),
            )
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, db_error(e)))?;
        if active {
            return Err((StatusCode::CONFLICT, "An import is already running".into()));
        }
        db.execute("INSERT INTO jobs (status) VALUES ('running')", [])
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, db_error(e)))?;
        db.last_insert_rowid()
    };
    tokio::task::spawn_blocking(move || {
        let result = run_import(&app, id);
        match app.db.lock() {
            Ok(db) => {
                let (status, error) = match result {
                    Ok(()) => ("completed", String::new()),
                    Err(error) => ("failed", error),
                };
                if let Err(error) = db.execute(
                    "UPDATE jobs SET status = ?1, error = ?2 WHERE id = ?3",
                    params![status, error, id],
                ) {
                    eprintln!("Failed to record job result: {error}");
                }
            }
            Err(error) => eprintln!("Failed to lock job database: {error}"),
        };
    });
    Ok(StatusCode::ACCEPTED)
}

fn update(
    db: &Mutex<Connection>,
    id: i64,
    total: usize,
    completed: usize,
    current: &str,
) -> Result<(), String> {
    let db = db.lock().map_err(db_error)?;
    db.execute(
        "UPDATE jobs SET total = ?1, completed = ?2, current = ?3 WHERE id = ?4",
        params![total as i64, completed as i64, current, id],
    )
    .map_err(db_error)?;
    Ok(())
}

fn run_import(app: &App, id: i64) -> Result<(), String> {
    let root = fs::canonicalize(&app.source).map_err(|e| format!("Source unavailable: {e}"))?;
    let destination =
        fs::canonicalize(&app.destination).map_err(|e| format!("Destination unavailable: {e}"))?;
    if root.starts_with(&destination) || destination.starts_with(&root) {
        return Err("Source and destination must not overlap".into());
    }
    let dcim = root.join("DCIM");
    if !dcim.is_dir()
        || fs::symlink_metadata(&dcim)
            .map_err(db_error)?
            .file_type()
            .is_symlink()
    {
        return Err("Card has no regular DCIM directory".into());
    }
    let mut files = Vec::new();
    for entry in WalkDir::new(&dcim).follow_links(false) {
        let entry = entry.map_err(db_error)?;
        if entry.file_type().is_symlink() {
            return Err(format!("Symlink rejected: {}", entry.path().display()));
        }
        if entry.file_type().is_file() {
            files.push(entry.path().to_path_buf());
        } else if !entry.file_type().is_dir() {
            return Err(format!(
                "Unsupported source entry: {}",
                entry.path().display()
            ));
        }
    }
    if files.is_empty() {
        return Err("DCIM contains no files".into());
    }
    files.sort();
    for (index, source) in files.iter().enumerate() {
        let relative = source.strip_prefix(&root).map_err(db_error)?;
        let target = destination.join(relative);
        let parent = target.parent().ok_or("Destination has no parent")?;
        prepare_destination(&destination, parent)?;
        update(&app.db, id, files.len(), index, &relative.to_string_lossy())?;
        copy_verified(source, &target).map_err(|e| format!("{}: {e}", relative.display()))?;
        update(
            &app.db,
            id,
            files.len(),
            index + 1,
            &relative.to_string_lossy(),
        )?;
    }
    Ok(())
}

fn prepare_destination(root: &Path, parent: &Path) -> Result<(), String> {
    let relative = parent.strip_prefix(root).map_err(db_error)?;
    let mut path = root.to_path_buf();
    for component in relative.components() {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Err(format!("Unsafe destination directory: {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&path).map_err(db_error)?;
            }
            Err(error) => return Err(db_error(error)),
        }
    }
    Ok(())
}

fn initialize(path: &Path) -> Result<Connection, String> {
    let db = Connection::open(path).map_err(db_error)?;
    db.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE IF NOT EXISTS jobs (
            id INTEGER PRIMARY KEY, status TEXT NOT NULL, total INTEGER NOT NULL DEFAULT 0,
            completed INTEGER NOT NULL DEFAULT 0, current TEXT NOT NULL DEFAULT '',
            error TEXT NOT NULL DEFAULT '', created TEXT NOT NULL DEFAULT (datetime('now'))
        );
        UPDATE jobs SET status = 'interrupted', error = 'Service restarted during import' WHERE status = 'running';")
        .map_err(db_error)?;
    Ok(db)
}

fn router(app: App) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/app.js", get(script))
        .route("/style.css", get(css))
        .route("/api/jobs", get(history))
        .route("/api/events", get(events))
        .route("/api/import", post(start))
        .layer(middleware::from_fn_with_state(app.clone(), authenticate))
        .with_state(app)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let password = std::env::var("IMPORTER_PASSWORD")?;
    if password.len() < 16 || password.contains(':') {
        return Err("IMPORTER_PASSWORD must contain at least 16 characters and no colon".into());
    }
    let app = App {
        source: std::env::var("IMPORTER_SOURCE")
            .unwrap_or_else(|_| "/card".into())
            .into(),
        destination: std::env::var("IMPORTER_DESTINATION")
            .unwrap_or_else(|_| "/photos".into())
            .into(),
        password_hash: Sha256::digest(password.as_bytes()).into(),
        db: Arc::new(Mutex::new(initialize(Path::new(
            &std::env::var("IMPORTER_DATABASE").unwrap_or_else(|_| "/data/importer.sqlite".into()),
        ))?)),
    };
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
        db.execute("INSERT INTO jobs (status) VALUES ('running')", [])
            .unwrap();
        let id = db.last_insert_rowid();
        let app = App {
            source,
            destination,
            password_hash: [0; 32],
            db: Arc::new(Mutex::new(db)),
        };
        (dir, app, id)
    }

    #[test]
    fn imports_recursive_dcim_and_fails_without_overwriting() {
        let (_dir, app, id) = setup();
        let source = app.source.join("DCIM/100FUJI/DSCF0001.RAF");
        fs::write(&source, b"raw").unwrap();
        fs::write(app.source.join("ignored"), b"ignored").unwrap();
        run_import(&app, id).unwrap();
        assert_eq!(
            fs::read(app.destination.join("DCIM/100FUJI/DSCF0001.RAF")).unwrap(),
            b"raw"
        );
        assert!(!app.destination.join("ignored").exists());
        fs::write(&source, b"changed").unwrap();
        assert!(run_import(&app, id).is_err());
        assert_eq!(
            fs::read(app.destination.join("DCIM/100FUJI/DSCF0001.RAF")).unwrap(),
            b"raw"
        );
        assert_eq!(fs::read(source).unwrap(), b"changed");
    }

    #[test]
    fn restart_marks_running_job_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        let db = initialize(&path).unwrap();
        db.execute("INSERT INTO jobs (status) VALUES ('running')", [])
            .unwrap();
        drop(db);
        let db = initialize(&path).unwrap();
        assert_eq!(jobs(&db).unwrap()[0].status, "interrupted");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_source_and_destination_symlinks() {
        use std::os::unix::fs::symlink;
        let (dir, app, id) = setup();
        let external = dir.path().join("external");
        fs::create_dir(&external).unwrap();
        symlink(&external, app.source.join("DCIM/link")).unwrap();
        assert!(run_import(&app, id).is_err());
        fs::remove_file(app.source.join("DCIM/link")).unwrap();
        fs::write(app.source.join("DCIM/100FUJI/photo.jpg"), b"photo").unwrap();
        symlink(&external, app.destination.join("DCIM")).unwrap();
        assert!(run_import(&app, id).is_err());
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
        let auth = format!("Basic {}", STANDARD.encode("admin:strong-test-password"));
        let missing = Request::builder()
            .uri("/api/jobs")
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
            .header("authorization", &auth)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            service.clone().oneshot(cross_site).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let valid = Request::builder()
            .uri("/api/jobs")
            .header("authorization", &auth)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            service.oneshot(valid).await.unwrap().status(),
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn authenticated_import_runs_in_background() {
        use axum::body::Body;
        use http::Request;
        use tower::ServiceExt;
        let (_dir, mut app, _) = setup();
        app.db
            .lock()
            .unwrap()
            .execute("DELETE FROM jobs", [])
            .unwrap();
        app.password_hash = Sha256::digest(b"strong-test-password").into();
        fs::write(app.source.join("DCIM/100FUJI/picture.JPG"), b"image").unwrap();
        let service = router(app.clone());
        let auth = format!("Basic {}", STANDARD.encode("admin:strong-test-password"));
        let request = Request::builder()
            .method("POST")
            .uri("/api/import")
            .header("host", "nas.example")
            .header("origin", "https://nas.example")
            .header("authorization", auth)
            .body(Body::empty())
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
            fs::read(app.destination.join("DCIM/100FUJI/picture.JPG")).unwrap(),
            b"image"
        );
    }
}
