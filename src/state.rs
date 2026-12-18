use rusqlite::Connection;
use serde::Serialize;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};

use crate::db;

#[derive(Clone)]
pub(crate) struct App {
    pub(crate) source: PathBuf,
    pub(crate) destination: PathBuf,
    pub(crate) password_hash: [u8; 32],
    pub(crate) db: Arc<Mutex<Connection>>,
    pub(crate) sessions: Arc<Mutex<HashMap<String, Instant>>>,
    pub(crate) login_attempts: Arc<Mutex<LoginAttempts>>,
    pub(crate) secure_cookie: bool,
    pub(crate) reader_path: Option<PathBuf>,
    pub(crate) automount: Option<PathBuf>,
}

#[derive(Default)]
pub(crate) struct LoginAttempts {
    pub(crate) failures: u32,
    pub(crate) blocked_until: Option<Instant>,
}

#[derive(Serialize)]
pub(crate) struct Job {
    pub(crate) id: i64,
    pub(crate) folder: String,
    pub(crate) status: String,
    pub(crate) total: i64,
    pub(crate) completed: i64,
    pub(crate) current: String,
    pub(crate) error: String,
    pub(crate) created: String,
}

pub(crate) fn db_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn jobs(db: &Connection) -> Result<Vec<Job>, String> {
    db::list(db).map_err(db_error)
}
