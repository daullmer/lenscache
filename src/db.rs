use crate::state::Job;
use rusqlite::Connection;
use sea_query::{ColumnDef, Expr, Iden, Order, Query, SqliteQueryBuilder, Table};
use sea_query_rusqlite::RusqliteBinder;
use std::path::Path;

#[derive(Iden)]
enum Jobs {
    Table,
    Id,
    Status,
    Total,
    Completed,
    Current,
    Error,
    Created,
    Folder,
}

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let mut db = Connection::open(path)?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 0 {
        let tx = db.transaction()?;
        let create = Table::create()
            .table(Jobs::Table)
            .if_not_exists()
            .col(ColumnDef::new(Jobs::Id).integer().primary_key())
            .col(ColumnDef::new(Jobs::Status).text().not_null())
            .col(ColumnDef::new(Jobs::Total).integer().not_null().default(0))
            .col(
                ColumnDef::new(Jobs::Completed)
                    .integer()
                    .not_null()
                    .default(0),
            )
            .col(ColumnDef::new(Jobs::Current).text().not_null().default(""))
            .col(ColumnDef::new(Jobs::Error).text().not_null().default(""))
            .col(
                ColumnDef::new(Jobs::Created)
                    .text()
                    .not_null()
                    .default(Expr::current_timestamp()),
            )
            .build(SqliteQueryBuilder);
        tx.execute(&create, [])?;
        let alter = Table::alter()
            .table(Jobs::Table)
            .add_column(ColumnDef::new(Jobs::Folder).text().not_null().default(""))
            .build(SqliteQueryBuilder);
        tx.execute(&alter, [])?;
        tx.pragma_update(None, "user_version", 1)?;
        tx.commit()?;
    } else if version != 1 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let (query, values) = Query::update()
        .table(Jobs::Table)
        .values([
            (Jobs::Status, "interrupted".into()),
            (Jobs::Error, "Service restarted during import".into()),
        ])
        .and_where(Expr::col(Jobs::Status).eq("running"))
        .build_rusqlite(SqliteQueryBuilder);
    db.execute(&query, &*values.as_params())?;
    Ok(db)
}

pub fn list(db: &Connection) -> rusqlite::Result<Vec<Job>> {
    let (query, values) = Query::select()
        .columns([
            Jobs::Id,
            Jobs::Status,
            Jobs::Total,
            Jobs::Completed,
            Jobs::Current,
            Jobs::Error,
            Jobs::Created,
            Jobs::Folder,
        ])
        .from(Jobs::Table)
        .order_by(Jobs::Id, Order::Desc)
        .limit(50)
        .build_rusqlite(SqliteQueryBuilder);
    let mut statement = db.prepare(&query)?;
    let rows = statement.query_map(&*values.as_params(), |row| {
        Ok(Job {
            id: row.get(0)?,
            status: row.get(1)?,
            total: row.get(2)?,
            completed: row.get(3)?,
            current: row.get(4)?,
            error: row.get(5)?,
            created: row.get(6)?,
            folder: row.get(7)?,
        })
    })?;
    rows.collect()
}

pub fn active(db: &Connection) -> rusqlite::Result<bool> {
    let (query, values) = Query::select()
        .column(Jobs::Id)
        .from(Jobs::Table)
        .and_where(Expr::col(Jobs::Status).eq("running"))
        .limit(1)
        .build_rusqlite(SqliteQueryBuilder);
    let mut statement = db.prepare(&query)?;
    statement.exists(&*values.as_params())
}

pub fn insert(db: &Connection, folder: &str) -> rusqlite::Result<i64> {
    let (query, values) = Query::insert()
        .into_table(Jobs::Table)
        .columns([Jobs::Status, Jobs::Folder])
        .values_panic(["running".into(), folder.into()])
        .build_rusqlite(SqliteQueryBuilder);
    db.execute(&query, &*values.as_params())?;
    Ok(db.last_insert_rowid())
}

pub fn finish(db: &Connection, id: i64, status: &str, error: &str) -> rusqlite::Result<()> {
    let (query, values) = Query::update()
        .table(Jobs::Table)
        .values([(Jobs::Status, status.into()), (Jobs::Error, error.into())])
        .and_where(Expr::col(Jobs::Id).eq(id))
        .build_rusqlite(SqliteQueryBuilder);
    db.execute(&query, &*values.as_params())?;
    Ok(())
}

pub fn progress(
    db: &Connection,
    id: i64,
    total: usize,
    completed: usize,
    current: &str,
) -> rusqlite::Result<()> {
    let (query, values) = Query::update()
        .table(Jobs::Table)
        .values([
            (Jobs::Total, (total as i64).into()),
            (Jobs::Completed, (completed as i64).into()),
            (Jobs::Current, current.into()),
        ])
        .and_where(Expr::col(Jobs::Id).eq(id))
        .build_rusqlite(SqliteQueryBuilder);
    db.execute(&query, &*values.as_params())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_legacy_database_without_losing_history() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("jobs.sqlite");
        let db = open(&path).unwrap();
        insert(&db, "old").unwrap();
        let alter = Table::alter()
            .table(Jobs::Table)
            .drop_column(Jobs::Folder)
            .build(SqliteQueryBuilder);
        db.execute(&alter, []).unwrap();
        db.pragma_update(None, "user_version", 0).unwrap();
        drop(db);

        let db = open(&path).unwrap();
        let history = list(&db).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, "interrupted");
        assert_eq!(history[0].folder, "");
    }
}
