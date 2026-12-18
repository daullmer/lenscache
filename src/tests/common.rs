use std::{
    collections::HashMap,
    fs,
    sync::{Arc, Mutex},
};

use crate::{
    db,
    server::initialize,
    state::{App, LoginAttempts},
};

pub(super) fn setup() -> (tempfile::TempDir, App, i64) {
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
