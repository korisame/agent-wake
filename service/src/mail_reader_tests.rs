//! Exercise the reader's actual socket loop on an ephemeral Mail index.
//! No changes to home resolution, TCC or paths in the production executable.
use super::*;
use agent_wake::sources::Cursor;
use rusqlite::Connection;
use std::thread;

fn setup() -> Result<(tempfile::TempDir, Connection, Source)> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().canonicalize()?;
    let file = App::Mail.db(&home);
    std::fs::create_dir_all(file.parent().unwrap())?;
    let db = Connection::open(file)?;
    db.execute_batch("PRAGMA journal_mode=WAL;
      CREATE TABLE mailboxes(url TEXT,source INTEGER);
      INSERT INTO mailboxes VALUES ('imap://example/All',NULL),('imap://example/Inbox',1);
      CREATE TABLE labels(message_id INTEGER,mailbox_id INTEGER,PRIMARY KEY(message_id,mailbox_id));
      CREATE TABLE addresses(address TEXT);
      CREATE TABLE subjects(subject TEXT);
      CREATE TABLE messages(rowid INTEGER PRIMARY KEY AUTOINCREMENT,mailbox INTEGER DEFAULT 1,
      conversation_id INTEGER DEFAULT 42,sender INTEGER,subject INTEGER, deleted INTEGER DEFAULT 0,
      date_received INTEGER DEFAULT 1,message_id INTEGER DEFAULT 0,global_message_id INTEGER DEFAULT 0,
      body TEXT DEFAULT 'never-export-this-text');")?;
    let source = Source::Mail {
        mailbox: 2,
        from: None,
        conversation: Some(42),
        subject: None,
    };
    available(&home)?;
    Ok((dir, db, source))
}

fn client(
    dir: &Path,
    source: Source,
    cursor: Cursor,
) -> Result<(UnixStream, thread::JoinHandle<Result<()>>)> {
    let (parent, mut reader) = UnixStream::pair()?;
    parent.set_read_timeout(Some(Duration::from_secs(5)))?;
    let home = dir.canonicalize()?;
    let worker = thread::spawn(move || {
        listen(
            &home,
            &mut reader,
            Query {
                source,
                cursor,
                since: 0,
            },
        )
    });
    Ok((parent, worker))
}
fn next(stream: &mut UnixStream) -> Result<(Cursor, bool)> {
    let reply: Reply = ipc::receive(stream)?;
    let Reply::Snapshot { cursor, hit } = reply else {
        anyhow::bail!("missing reader snapshot")
    };
    ensure!(!serde_json::to_string(&cursor)?.contains("never-export-this-text"));
    Ok((*cursor, hit))
}

#[test]
fn label_commit_after_reader_reconnection_feeds_the_same_watch() -> Result<()> {
    let (dir, db, source) = setup()?;
    let c = source.snapshot(dir.path(), None)?;
    let (mut sock, worker) = client(dir.path(), source.clone(), c.clone())?;
    assert_eq!(next(&mut sock)?, (c, false));
    db.execute_batch("INSERT INTO messages(message_id) VALUES(801),(801),(802)")?;
    let (at, hit) = next(&mut sock)?;
    assert!(!hit);
    assert_eq!(at.awaiting_labels, [1, 2, 3]);
    drop(sock);
    worker.join().unwrap()?;
    let (mut sock, worker) = client(dir.path(), source, at.clone())?;
    assert_eq!(next(&mut sock)?, (at, false));
    db.execute_batch("INSERT INTO labels SELECT rowid,2 FROM messages")?;
    let (after, hit) = next(&mut sock)?;
    assert!(hit);
    assert_eq!(after.matches, [1, 3]);
    assert!(after.awaiting_labels.is_empty());
    worker.join().unwrap()?;
    Ok(())
}

#[test]
fn duplicate_label_page_drains_before_waiting_for_more_writes() -> Result<()> {
    let (dir, db, source) = setup()?;
    let mut c = source.snapshot(dir.path(), None)?;
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<129)
        INSERT INTO messages(message_id) SELECT CASE WHEN i<129 THEN 1 ELSE 2 END FROM n;",
    )?;
    assert!(!source.check(dir.path(), &mut c, 0, false)?);
    assert_eq!(c.awaiting_labels.len(), 129);
    // The first page is entirely made of copies of an earlier physical match.
    c.last = Some(sha2_digest("1"));
    db.execute_batch("INSERT INTO labels SELECT rowid,2 FROM messages")?;
    let (mut sock, worker) = client(dir.path(), source, c)?;
    let (partial, hit) = next(&mut sock)?;
    assert!(!hit);
    assert_eq!(partial.awaiting_labels, [129]);
    let (after, hit) = next(&mut sock)?;
    assert!(hit);
    assert_eq!(after.matches, [129]);
    worker.join().unwrap()?;
    Ok(())
}
fn sha2_digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(text))
}

#[test]
fn reader_keeps_filters_and_audit_across_reopen() -> Result<()> {
    let (dir, db, source) = setup()?;
    let mut c = source.snapshot(dir.path(), None)?;
    db.execute_batch(
        "INSERT INTO addresses VALUES('service@example.org');
      INSERT INTO subjects VALUES('Digest notice: a'),('Digest notice: b'),('Decision');
      INSERT INTO messages(message_id,sender,subject) VALUES(101,1,1);
      INSERT INTO labels VALUES(1,2)",
    )?;
    assert!(source.check(dir.path(), &mut c, 0, false)?);
    let mut q = agent_wake::quiet::Quiet::default();
    q.learn(&db, &source, &c, 0, 1, true)?;
    c.quiet = Some(Box::new(q));
    c.matches.clear();
    db.execute_batch(
        "INSERT INTO messages(message_id,sender,subject) VALUES(102,1,2),(102,1,2);
      INSERT INTO labels VALUES(2,2),(3,2)",
    )?;
    let (mut sock, worker) = client(dir.path(), source.clone(), c.clone())?;
    let (after, hit) = next(&mut sock)?;
    assert!(!hit);
    let stats = after.quiet.as_ref().unwrap();
    assert!(stats.compatible(c.quiet.as_ref().unwrap(), 0));
    assert_eq!((stats.cycles, stats.skipped), (1, 1));
    assert!(!serde_json::to_string(&after)?.contains("Digest notice"));
    drop(sock);
    worker.join().unwrap()?;
    db.execute_batch(
        "INSERT INTO messages(message_id,sender,subject) VALUES(103,1,2),(104,1,3);
      INSERT INTO labels VALUES(4,2),(5,2)",
    )?;
    let (mut sock, worker) = client(dir.path(), source, after.clone())?;
    let (mixed, hit) = next(&mut sock)?;
    assert!(hit);
    assert_eq!(mixed.matches, [5]);
    let stats = mixed.quiet.as_ref().unwrap();
    assert!(stats.compatible(after.quiet.as_ref().unwrap(), 1));
    assert_eq!((stats.cycles, stats.skipped), (1, 2));
    worker.join().unwrap()?;
    Ok(())
}

#[test]
fn reader_refuses_non_mail_queries_before_touching_files() -> Result<()> {
    let (mut parent, _) = UnixStream::pair()?;
    let request = Query {
        source: Source::Signal {
            name: "unrelated".into(),
        },
        cursor: Cursor::default(),
        since: 0,
    };
    assert!(listen(Path::new("/"), &mut parent, request).is_err());
    Ok(())
}
