use chatty_storage::{open_reader, open_writer};
use rusqlite::{Connection, ErrorCode, TransactionBehavior};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

fn tail(db: &Connection) -> rusqlite::Result<u64> {
    let bytes = db.query_row("SELECT tail FROM channels WHERE channel = 'dev'", [], |r| {
        r.get(0)
    })?;
    Ok(u64::from_be_bytes(bytes))
}

#[test]
fn a_reader_keeps_one_snapshot_while_a_writer_commits() -> TestResult {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("board.db");
    let mut writer = open_writer(&file)?;
    let sync: i64 = writer.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
    assert_eq!(sync, 2); // FULL
    writer.execute("INSERT INTO channels (channel) VALUES ('dev')", [])?;
    let mut reader = open_reader(&file)?;
    let snapshot = reader.transaction()?;
    assert_eq!(tail(&snapshot)?, 0);

    let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let first = 1_u64.to_be_bytes();
    tx.execute("UPDATE channels SET tail = ?1", [first])?;
    tx.execute(
        "INSERT INTO publications VALUES ('dev', ?1, 'ci', 'k', 'note', 'built')",
        [first],
    )?;
    tx.execute(
        "INSERT INTO subscriptions VALUES ('dev', 'review', ?1)",
        [first],
    )?;
    tx.commit()?;
    assert_eq!(tail(&snapshot)?, 0);
    snapshot.commit()?;
    assert_eq!(tail(&reader)?, 1);
    assert_eq!(
        reader
            .execute("DELETE FROM channels", [])
            .unwrap_err()
            .sqlite_error_code(),
        Some(ErrorCode::ReadOnly)
    );
    drop(reader);
    drop(writer);

    let reopened = open_writer(&file)?;
    assert_eq!(tail(&reopened)?, 1);
    let cursor: [u8; 8] =
        reopened.query_row("SELECT cursor FROM subscriptions", [], |r| r.get(0))?;
    assert_eq!(cursor, first);
    Ok(())
}

#[test]
fn constraints_and_rollback_protect_identity() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut db = open_writer(&dir.path().join("board.db"))?;
    let insert = "INSERT INTO publications VALUES ('dev', ?1, 'ci', ?2, 'note', 'built')";
    let first = 1_u64.to_be_bytes();
    let second = 2_u64.to_be_bytes();
    let constraint = Some(ErrorCode::ConstraintViolation);
    assert_eq!(
        db.execute(insert, (first, "k"))
            .unwrap_err()
            .sqlite_error_code(),
        constraint
    );
    db.execute("INSERT INTO channels (channel) VALUES ('dev')", [])?;
    {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("UPDATE channels SET tail = ?1", [first])?;
        tx.execute(insert, (first, "k"))?;
        for invalid in [(first, "different"), (second, "k"), ([0; 8], "zero")] {
            assert_eq!(
                tx.execute(insert, invalid).unwrap_err().sqlite_error_code(),
                constraint
            );
        }
        // Drop before commit, including the update of the channel tail.
    }
    assert_eq!(tail(&db)?, 0);
    assert!(!db.prepare("SELECT 1 FROM publications")?.exists([])?);
    Ok(())
}

#[test]
fn positions_sort_across_the_signed_integer_boundary() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = open_writer(&dir.path().join("board.db"))?;
    let low = i64::MAX as u64;
    let high = u64::MAX;
    db.execute(
        "INSERT INTO channels VALUES ('dev', ?1, ?2)",
        (low.to_be_bytes(), high.to_be_bytes()),
    )?;
    assert_eq!(tail(&db)?, high);
    assert_eq!(
        db.execute("UPDATE channels SET tail = ?1", [(low - 1).to_be_bytes()])
            .unwrap_err()
            .sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation)
    );
    Ok(())
}

#[test]
fn startup_rejects_a_newer_schema() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("board.db");
    open_writer(&path)?.execute_batch("PRAGMA user_version = 3;")?;
    assert!(
        open_writer(&path)
            .unwrap_err()
            .to_string()
            .contains("version 3")
    );
    Ok(())
}

#[test]
fn upgrade_preserves_existing_positions_and_does_not_invent_peers() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("board.db");
    let db = Connection::open(&path)?;
    db.execute_batch(include_str!("../src/001_core.sql"))?;
    db.execute_batch(
        "INSERT INTO channels VALUES ('dev', zeroblob(8), x'0000000000000001');
         INSERT INTO publications VALUES ('dev', x'0000000000000001', 'ci', 'k', 'note', 'plain');
         INSERT INTO subscriptions VALUES ('dev', 'review', zeroblob(8));",
    )?;
    drop(db);
    let db = open_writer(&path)?;
    assert_eq!(tail(&db)?, 1);
    assert!(db.prepare("SELECT 1 FROM subscriptions")?.exists([])?);
    assert!(!db.prepare("SELECT 1 FROM memberships")?.exists([])?);
    assert!(!db.prepare("SELECT 1 FROM agent_posts")?.exists([])?);
    Ok(())
}
