//! SQLite connection policy and core schema for the Chatty board.

use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::{error::Error, path::Path};

/// Open before accepting commands. The board owns one writer per database.
pub fn open_writer(path: &Path) -> Result<Connection, Box<dyn Error + Send + Sync>> {
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    let mode: String = db.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if mode != "wal" {
        return Err(format!("expected WAL journaling, SQLite selected {mode}").into());
    }
    db.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;")?;

    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match version {
        0..=2 => {
            if version == 0 {
                tx.execute_batch(include_str!("001_core.sql"))?;
            }
            if version < 2 {
                tx.execute_batch(include_str!("002_collaboration.sql"))?;
            }
        }
        other => return Err(format!("unsupported Chatty schema version {other}").into()),
    }
    tx.commit()?;
    Ok(db)
}

/// Open after migration. Use one short read transaction per snapshot.
pub fn open_reader(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
}
