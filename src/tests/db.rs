use crate::{db, server::initialize, state::jobs};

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
