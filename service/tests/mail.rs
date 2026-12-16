//! Model Mail's two separate commits without opening a real user's database.
mod support;
use agent_wake::{
    events::Events,
    mailset::MailSet,
    sources::{App, Cursor, Source, mark},
};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use std::{path::Path, time::Duration};

fn index(home: &Path) -> Result<Connection> {
    let path = App::Mail.db(home);
    std::fs::create_dir_all(path.parent().unwrap())?;
    let db = Connection::open(path)?;
    db.execute_batch("PRAGMA journal_mode=WAL;
      CREATE TABLE mailboxes(url TEXT,source INTEGER);
      INSERT INTO mailboxes VALUES ('imap://example/All',NULL),('imap://example/INBOX',1),
      ('imap://example/Sent',1),('imap://example/Spam',NULL),('imap://foreign/All',NULL),
      ('imap://foreign/INBOX',5),('imap://example/Wrong',5);
      CREATE TABLE labels(message_id INTEGER,mailbox_id INTEGER,PRIMARY KEY(message_id,mailbox_id)) WITHOUT ROWID;
      CREATE TABLE addresses(address TEXT);
      INSERT INTO addresses VALUES ('Sender@EXAMPLE.ORG'),('me@example.org');
      CREATE TABLE subjects(subject TEXT);
      INSERT INTO subjects VALUES ('Re Ticket 84'),('Something else');
      CREATE TABLE messages(rowid INTEGER PRIMARY KEY AUTOINCREMENT,mailbox INTEGER,
      conversation_id INTEGER DEFAULT 22,sender INTEGER DEFAULT 1,subject INTEGER DEFAULT 1,
      deleted INTEGER DEFAULT 0,date_received INTEGER DEFAULT 300,message_id INTEGER DEFAULT 0,
      global_message_id INTEGER DEFAULT 0);
      INSERT INTO messages(mailbox) VALUES(1);")?;
    Ok(db)
}
fn inbox() -> Source {
    Source::Mail {
        mailbox: 2,
        from: Some("sender@example.org".into()),
        conversation: Some(22),
        subject: Some("ticket 84".into()),
    }
}

/// The real Mail process is used only to bind the observer lifetime. Its
/// contents are never needed. All events and case outcomes below are fixtures.
#[test]
#[ignore = "requires one open Mail process on macOS"]
fn pending_review_reopens_only_for_the_same_case() -> Result<()> {
    use support::{command, first, run};
    let d = tempfile::tempdir()?;
    let h = d.path();
    let db = index(h)?;
    // This disposable HOME has no launchd job to start a new listener when
    // the first match empties the pending directory.
    let (_service, anchor) = first(h, &["watch", "--target", "wait", "signal", "test-anchor"])?;
    let anchor_id = anchor["id"].as_str().unwrap();
    let mark = run(h, &["mark", "mail"])?;
    assert_eq!(mark, 1);
    db.execute_batch(
        "INSERT INTO subjects VALUES('Review update'), ('Request received');
        INSERT INTO messages(mailbox,subject,conversation_id,sender)
        VALUES(1,4,22,1),(1,3,24,1),(1,3,22,2),(5,3,22,1),(1,3,22,1);
        INSERT INTO labels VALUES(2,2),(3,2),(4,2),(5,6),(6,2);",
    )?;
    // A valid notice arrived while the authorized request was being verified.
    let arm = run(
        h,
        &[
            "watch",
            "--target",
            "wait",
            "--after",
            &mark.to_string(),
            "mail",
            "--mailbox",
            "2",
            "--from",
            "sender@example.org",
            "--conversation",
            "22",
            "--subject",
            "Review update",
        ],
    )?;
    let id = arm["id"].as_str().unwrap();
    let hit = run(h, &["await", id, "--generation", "1", "--timeout", "6"])?;
    assert_eq!(hit["state"], "matched");
    let info = run(h, &["show", id])?;
    assert_eq!(info["cursor"]["matches"], serde_json::json!([6]));
    // An independent check of the case still says "under review".
    let next = run(h, &["rearm", id, "--generation", "1"])?;
    assert_eq!(next["generation"], 2);
    assert_eq!(next["state"], "armed");
    db.execute_batch(
        "INSERT INTO messages(mailbox,subject) VALUES(1,4),(1,3);
        INSERT INTO labels VALUES(7,2);",
    )?;
    assert!(
        !command(h, &["await", id, "--generation", "2", "--timeout", "1"])
            .output()?
            .status
            .success()
    );
    assert_eq!(run(h, &["show", id])?["phase"], "armed");
    db.execute_batch("INSERT INTO labels VALUES(8,2);")?;
    let final_hit = run(h, &["await", id, "--generation", "2", "--timeout", "6"])?;
    assert_eq!(final_hit["state"], "matched");
    assert_eq!(
        run(h, &["show", id])?["cursor"]["matches"],
        serde_json::json!([8])
    );
    // Close only after the separate outcome check, never on the auto-receipt.
    run(h, &["finish", id, "--generation", "2"])?;
    assert_eq!(
        run(h, &["stop", id, "--generation", "2"])?["state"],
        "absent"
    );
    assert_eq!(
        run(h, &["stop", anchor_id, "--generation", "1"])?["state"],
        "stopped"
    );
    let list = command(h, &["list", "--all"]).output()?;
    assert!(list.status.success() && list.stdout.is_empty());
    Ok(())
}
fn group(folders: Vec<i64>) -> Source {
    Source::MailSet(Box::new(MailSet {
        mailboxes: folders,
        from: vec![],
        domain: vec!["example.org".into()],
        conversation: vec![],
        subject: vec![],
        exclude_from: vec!["me@example.org".into()],
        reconcile_seconds: None,
    }))
}
#[test]
fn label_added_after_message_and_restart_is_not_lost() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let db = index(h)?;
    let source = inbox();
    let mut c = source.snapshot(h, None)?;
    let mut ev = Events::new()?;
    source.subscribe(h, &c, &mut ev)?;
    db.execute_batch(
        "INSERT INTO messages(mailbox) VALUES(1);
        INSERT INTO labels VALUES(2,3);
        INSERT INTO messages(mailbox) VALUES(5);
        INSERT INTO labels VALUES(1,2),(3,2);
        INSERT INTO messages(mailbox,subject) VALUES(1,2);
        INSERT INTO messages(mailbox,sender) VALUES(1,2);
        INSERT INTO messages(mailbox,conversation_id) VALUES(1,99);
        INSERT INTO labels VALUES(4,2),(5,2),(6,2);",
    )?;
    ensure!(ev.wait(Duration::from_secs(2))?);
    assert!(!source.check(h, &mut c, 0, false)?);
    assert_eq!(c.position, 6);
    assert_eq!(c.awaiting_labels, [2]);
    let stored = serde_json::to_string(&c)?;
    assert!(!stored.to_ascii_lowercase().contains("ticket"));
    let mut c: Cursor = serde_json::from_str(&stored)?;
    db.execute_batch("BEGIN;INSERT INTO labels VALUES(2,2);")?;
    assert!(!source.check(h, &mut c, 0, false)?);
    db.execute_batch("COMMIT;")?;
    assert!(source.check(h, &mut c, 0, false)?);
    assert_eq!(c.matches, [2]);
    assert!(c.awaiting_labels.is_empty());
    assert!(!source.check(h, &mut c, 0, false)?);
    db.execute_batch("UPDATE mailboxes SET source=4 WHERE rowid=2")?;
    assert!(source.check(h, &mut c, 0, false).is_err());
    Ok(())
}
#[test]
fn grouped_direct_and_virtual_folders_are_scoped_and_deduplicated() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let db = index(h)?;
    for invalid in [vec![2, 6], vec![7]] {
        assert!(group(invalid).snapshot(h, None).is_err())
    }
    let source = group(vec![2, 4]);
    let mut c = source.snapshot(h, None)?;
    let all = group(vec![1, 2, 3, 4]);
    let mut legacy = all.snapshot(h, None)?;
    assert!(legacy.stamp.is_empty());
    db.execute_batch("INSERT INTO messages(mailbox,message_id,sender) VALUES(1,98,1),(4,98,1),(1,100,2),(1,102,1),(1,199,1);
        INSERT INTO labels VALUES(2,2),(4,2),(5,3);
        UPDATE messages SET deleted=1 WHERE rowid=6;")?;
    assert!(source.check(h, &mut c, 0, false)?);
    assert_eq!(c.matches, [2]);
    assert_eq!(c.awaiting_labels, [5]);
    assert!(all.check(h, &mut legacy, 0, false)?);
    assert_eq!(legacy.matches, [2, 5]);
    db.execute_batch("DELETE FROM messages WHERE rowid>=5")?;
    assert_eq!(mark(&db, App::Mail)?, 6);
    assert!(!source.check(h, &mut c, 0, false)?);
    assert!(c.awaiting_labels.is_empty());
    Ok(())
}
#[test]
fn bulk_late_labels_and_fresh_arrivals_page_without_skips() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let db = index(h)?;
    let source = inbox();
    let mut c = source.snapshot(h, None)?;
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<300)
        INSERT INTO messages(mailbox) SELECT 1 FROM n",
    )?;
    assert!(!source.check(h, &mut c, 0, false)?);
    assert_eq!(c.awaiting_labels.len(), 300);
    db.execute_batch("INSERT INTO messages(mailbox) VALUES(1),(1); INSERT INTO labels SELECT rowid,2 FROM messages")?;
    let mut seen = vec![];
    while source.check(h, &mut c, 0, false)? {
        seen.extend_from_slice(&c.matches);
        ensure!(seen.len() <= 302);
    }
    assert_eq!(seen, (2..=303).collect::<Vec<i64>>());
    assert!(c.awaiting_labels.is_empty());
    Ok(())
}
#[test]
#[ignore = "requires one open Mail process on macOS"]
fn transfer_from_an_old_reader_requires_scope_and_preserves_an_unread_arrival() -> Result<()> {
    use agent_wake::process;
    use serde_json::json;
    use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};
    use support::{command, first, run};
    let temp = tempfile::tempdir()?;
    let h = temp.path().canonicalize()?;
    let db = index(&h)?;
    let (_service, anchor) = first(
        &h,
        &["watch", "--target", "wait", "signal", "transfer-anchor"],
    )?;
    let source = group(vec![4]);
    let cursor = source.snapshot(&h, None)?;
    let id = uuid::Uuid::new_v4().to_string();
    // Represent a healthy helper with this test's PID. It cannot consume
    // the arrival, so a replacement that rebases its cursor loses the test.
    let pid = std::process::id();
    let state = json!({"id":id,"session":"","target":"wait","cwd":h,"source":source,
        "cursor":cursor,"runtime":{"boot":process::boot()?,"birth":process::birth(pid)?,"bridge":true},
        "phase":"armed","generation":7,"since":0,"emitted":false,"reader":pid,"worker":anchor["worker"],
        "changed":std::time::UNIX_EPOCH.elapsed()?.as_secs(),"retry":0,"attempts":0});
    let pending = h.join("Library/Application Support/Agent Wake/pending");
    let path = pending.join(&id);
    let stage = h.join("synthetic");
    let mut f = fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&stage)?;
    f.write_all(&serde_json::to_vec(&state)?)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&stage, &path)?;
    let show = || run(&h, &["show", &id]);
    assert_eq!(show()?["reader"], pid);
    let recover = |args: &[&str]| command(&h, args).output();
    assert!(recover(&["recover"])?.status.success());
    assert_eq!(show()?["reader"], pid);
    db.execute_batch("UPDATE mailboxes SET url='imap://changed/Spam' WHERE rowid=4;")?;
    assert!(!recover(&["recover", &id])?.status.success());
    assert_eq!(show()?["reader"], pid);
    db.execute_batch(
        "UPDATE mailboxes SET url='imap://example/Spam' WHERE rowid=4;
                      INSERT INTO messages(mailbox,message_id) VALUES(4,102)",
    )?;
    assert!(recover(&["recover", &id])?.status.success());
    let hit = run(&h, &["await", &id, "--generation", "7", "--timeout", "8"])?;
    assert_eq!(hit["state"], "matched");
    let delivered = show()?;
    assert_eq!(delivered["runtime"]["bridge"], false);
    assert_eq!(delivered["cursor"]["matches"], json!([2]));
    run(&h, &["finish", &id, "--generation", "7"])?;
    run(
        &h,
        &[
            "finish",
            anchor["id"].as_str().unwrap(),
            "--generation",
            "1",
        ],
    )?;
    Ok(())
}
#[test]
fn routine_templates_require_a_reviewed_identity_in_the_exact_scope() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let db = index(h)?;
    let source = group(vec![2, 4]);
    let mut c = source.snapshot(h, None)?;
    db.execute_batch(
        "INSERT INTO messages(mailbox,message_id,sender)
        VALUES (1,101,1),(4,101,2),(5,101,1),(1,101,1),(4,102,2),(4,103,1);
        INSERT INTO labels VALUES(2,2);",
    )?;
    assert!(source.check(h, &mut c, 0, false)?);
    assert_eq!(c.matches, [2, 7]);
    let mut q = agent_wake::quiet::Quiet::default();
    for invalid in [1, 3, 4, 5, 6, 8] {
        assert!(q.learn(&db, &source, &c, 0, invalid, false).is_err());
    }
    assert!(q.learn(&db, &source, &c, 301, 2, false).is_err());
    assert!(q.learn(&db, &group(vec![1]), &c, 0, 2, false).is_err());
    assert!(q.learn(&db, &source, &c, 0, 2, true).is_err());
    assert_eq!(q.count(), 0);
    q.learn(&db, &source, &c, 0, 2, false)?;
    q.learn(&db, &source, &c, 0, 7, false)?;
    assert_eq!(q.count(), 1);
    c.matches.clear();
    c.quiet = Some(Box::new(q));
    db.execute_batch(
        "INSERT INTO addresses VALUES ('client@example.org');
      INSERT INTO messages(mailbox,message_id,sender,subject)
      VALUES (4,104,1,1),(4,105,1,2),(4,106,3,1),(4,107,1,NULL),(1,104,1,1);
      INSERT INTO labels VALUES(12,2);",
    )?;
    assert!(source.check(h, &mut c, 0, false)?);
    assert_eq!(c.matches, [9, 10, 11]);
    assert_eq!(c.quiet.as_ref().unwrap().skipped, 1);
    let raw = serde_json::to_string(&c)?;
    for private in ["Sender@EXAMPLE.ORG", "Re Ticket 84", "Something else"] {
        assert!(!raw.contains(private));
    }
    Ok(())
}

#[test]
fn silent_pages_do_not_hide_a_later_update_or_late_label() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let db = index(h)?;
    let source = group(vec![2, 4]);
    let mut c = source.snapshot(h, None)?;
    db.execute_batch("INSERT INTO messages(mailbox) VALUES(4)")?;
    assert!(source.check(h, &mut c, 0, false)?);
    let mut q = agent_wake::quiet::Quiet::default();
    q.learn(&db, &source, &c, 0, 2, false)?;
    c.matches.clear();
    c.quiet = Some(Box::new(q));
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<260)
        INSERT INTO messages(mailbox) SELECT 4 FROM n;
        INSERT INTO messages(mailbox,subject) VALUES (1,2),(4,2)",
    )?;
    for page in 1..=2 {
        assert!(!source.check(h, &mut c, 0, false)?);
        assert_eq!(c.position, page * 128 + 2);
        assert!(c.matches.is_empty());
        c = serde_json::from_str(&serde_json::to_string(&c)?)?;
    }
    assert!(source.check(h, &mut c, 0, false)?);
    assert_eq!(c.matches, [264]);
    let policy = c.quiet.as_ref().unwrap();
    assert_eq!((policy.skipped, policy.cycles), (260, 2));
    assert_eq!(c.awaiting_labels, [263]);
    c.matches.clear();
    db.execute_batch("INSERT INTO labels VALUES(263,2)")?;
    assert!(source.check(h, &mut c, 0, false)?);
    assert_eq!(c.matches, [263]);
    assert!(!source.check(h, &mut c, 0, false)?);
    Ok(())
}

#[test]
fn refuse_overflow_instead_of_skipping_unknown_arrivals() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let db = index(h)?;
    let source = inbox();
    let mut c = source.snapshot(h, None)?;
    let before = c.clone();
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<513)
        INSERT INTO messages(mailbox) SELECT 1 FROM n",
    )?;
    assert!(source.check(h, &mut c, 0, false).is_err());
    assert_eq!(c, before);
    Ok(())
}

/// Verify that SIGTERM on an idle Mail host-events process runs Drop for Lease
/// and calls the configured mail-lifecycle.json release hook cleanly.
#[test]
#[ignore = "requires one open Mail process on macOS"]
fn sigterm_releases_mail_host_events_lifecycle_lease() -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::PermissionsExt, time::Instant};
    use support::{command, run};

    let d = tempfile::tempdir()?;
    let h = d.path().canonicalize()?;
    let _db = index(&h)?;
    run(&h, &["list"])?;
    let root = h.join("Library/Application Support/Agent Wake");
    let body = b"import sys\nif len(sys.argv) == 8 and sys.argv[1:5] == ['--app', 'mail', 'begin', '--holder'] and sys.argv[6:] == ['--operation', 'read']:\n    open('acquired', 'w').close()\n    print('deadbeef')\nelif sys.argv[1:] == ['--app', 'mail', 'end', 'deadbeef']:\n    open('released', 'x').close()\nelse:\n    sys.exit(1)\n";
    let script = h.join("mail-hook.py");
    fs::write(&script, body)?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o600))?;
    let config = root.join("mail-lifecycle.json");
    fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "script": script,
            "sha256": hex::encode(Sha256::digest(body)),
        }))?,
    )?;
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600))?;

    let mut source = inbox();
    source.normalize()?;
    let cursor = source.snapshot(&h, None)?;
    let id = uuid::Uuid::new_v4().to_string();
    let boot = agent_wake::process::boot()?;
    let state_lock = fs::File::options()
        .create(true)
        .append(true)
        .open(root.join("state.lock"))?;
    state_lock.lock()?;
    let mut child = command(&h, &["host-events", &id]).spawn()?;
    let pid = child.id();
    let birth = agent_wake::process::birth(pid)?;
    let watch = serde_json::json!({
        "id": id,
        "session": "",
        "target": "wait",
        "cwd": h,
        "source": source,
        "cursor": cursor,
        "since": 0,
        "until": null,
        "phase": "starting",
        "emitted": false,
        "generation": 1,
        "worker": 0,
        "changed": 1,
        "attempts": 0,
        "retry": 0,
        "fault": null,
        "reader": pid,
        "runtime": {"boot": boot, "birth": birth}
    });
    let path = root.join("pending").join(&id);
    fs::write(&path, serde_json::to_vec(&watch)?)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    state_lock.unlock()?;
    drop(state_lock);

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if h.join("acquired").is_file() && run(&h, &["show", &id])?["phase"] == "armed" {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "Mail host-events did not acquire lease and arm"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(!h.join("released").exists());

    let stopped = Instant::now();
    // SAFETY: positive PID of our own unreaped child.
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGTERM) }, 0);
    let status = child.wait()?;
    assert_eq!(
        status.code(),
        Some(0),
        "Mail host-events must exit cleanly on SIGTERM, got {status:?}"
    );
    assert!(
        stopped.elapsed() < Duration::from_secs(5),
        "Mail host-events took too long to stop ({:?})",
        stopped.elapsed()
    );
    assert!(
        h.join("released").is_file(),
        "Drop for Lease did not release Mail lifecycle hook on SIGTERM"
    );
    assert_eq!(run(&h, &["show", &id])?["phase"], "armed");
    Ok(())
}

/// Verify that when SIGTERM hits a Mail host-events process parked pre-submission
/// in deliver() -> codex::send() WHILE listener::serve is still running (and
/// Drop for Lease takes ~250ms), the live listener NEVER re-dispatches to the
/// dying host-events PID, never marks the watch Uncertain, releases the Mail
/// lease cleanly, and respawns a fresh host-events reader.
#[test]
#[ignore = "requires one open Mail process on macOS"]
fn sigterm_mail_host_events_with_live_listener_releases_lease_without_redispatch() -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::PermissionsExt, time::Instant};
    use support::{command, first, run};

    let d = tempfile::tempdir()?;
    let h = d.path().canonicalize()?;
    let db = index(&h)?;
    let (_svc, anchor) = first(&h, &["watch", "--target", "wait", "signal", "mail-anchor"])?;
    let root = h.join("Library/Application Support/Agent Wake");

    let body = b"import sys, time\nif len(sys.argv) == 8 and sys.argv[1:5] == ['--app', 'mail', 'begin', '--holder'] and sys.argv[6:] == ['--operation', 'read']:\n    print('deadbeef')\nelif sys.argv[1:] == ['--app', 'mail', 'end', 'deadbeef']:\n    time.sleep(0.25)\n    open('released', 'w').close()\nelse:\n    sys.exit(1)\n";
    let script = h.join("mail-hook.py");
    fs::write(&script, body)?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o600))?;
    let config = root.join("mail-lifecycle.json");
    fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "script": script,
            "sha256": hex::encode(Sha256::digest(body)),
        }))?,
    )?;
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600))?;

    let bin = h.join(".local/bin/codex");
    fs::create_dir_all(bin.parent().unwrap())?;
    fs::write(&bin, "#!/bin/sh\nexit 1\n")?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;

    let session = uuid::Uuid::new_v4().to_string();
    let codex_dir = h.join(".codex");
    fs::create_dir_all(&codex_dir)?;
    let cdb = Connection::open(codex_dir.join("state_5.sqlite"))?;
    cdb.execute_batch("CREATE TABLE threads(id TEXT, archived INTEGER);")?;
    cdb.execute("INSERT INTO threads VALUES(?1, 0)", [&session])?;
    drop(cdb);

    let digest = hex::encode(Sha256::digest(session.as_bytes()));
    let writer_lock = fs::File::options()
        .create(true)
        .append(true)
        .open(root.join(format!("codex-writer-{digest}.lock")))?;
    writer_lock.try_lock()?;

    let out = command(
        &h,
        &[
            "watch",
            "--target",
            "codex",
            "--session",
            &session,
            "--codex-idle-only",
            "mail",
            "--mailbox",
            "2",
            "--from",
            "sender@example.org",
            "--conversation",
            "22",
            "--subject",
            "ticket 84",
        ],
    )
    .output()?;
    ensure!(out.status.success(), "mail watch failed: {out:?}");
    let created: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let id = created["id"].as_str().unwrap().to_owned();
    let old_reader = created["reader"].as_u64().unwrap() as u32;

    // Trigger a matching Mail message so host-events enters Phase::Dispatching.
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;
    db.execute(
        "INSERT INTO messages(mailbox, date_received, message_id) VALUES(1, ?1, 77)",
        [now_secs],
    )?;
    db.execute("INSERT INTO labels VALUES(2, 2)", [])?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let state = run(&h, &["show", &id])?;
        if state["phase"] == "dispatching" && state["reader"] == u64::from(old_reader) {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "did not enter dispatching: {state}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    std::thread::sleep(Duration::from_millis(250));
    let _ = fs::remove_file(h.join("released"));

    // SIGTERM host-events while listener::serve is live and Mail Lease teardown takes 250ms.
    // SAFETY: positive PID of our own test host-events reader.
    assert_eq!(unsafe { libc::kill(old_reader as i32, libc::SIGTERM) }, 0);

    // Mid-teardown (while Drop for Lease is sleeping 250ms!), listener::serve must
    // ALREADY have seen !recovery::alive() and replaced old_reader instead of
    // re-dispatching to the dying PID.
    std::thread::sleep(Duration::from_millis(100));
    let mid = run(&h, &["show", &id])?;
    assert_ne!(
        mid["phase"], "uncertain",
        "watch became uncertain mid-teardown: {mid}"
    );
    assert!(
        !(mid["phase"] == "dispatching" && mid["reader"] == u64::from(old_reader)),
        "live listener re-dispatched to dying host-events PID {old_reader} during Drop for Lease: {mid}"
    );

    let deadline = Instant::now() + Duration::from_secs(8);
    let new_reader = loop {
        let state = run(&h, &["show", &id])?;
        assert_ne!(
            state["phase"], "uncertain",
            "live listener marked watch uncertain: {state}"
        );
        if h.join("released").is_file()
            && state["phase"] == "dispatching"
            && let Some(r) = state["reader"].as_u64()
            && r != u64::from(old_reader)
        {
            break r as u32;
        }
        ensure!(
            Instant::now() < deadline,
            "did not release lease and respawn fresh reader: {state}"
        );
        std::thread::sleep(Duration::from_millis(30));
    };

    run(&h, &["cancel", &id, "--generation", "1"])?;
    let exit_deadline = Instant::now() + Duration::from_secs(5);
    while agent_wake::process::birth(new_reader).is_ok() {
        ensure!(Instant::now() < exit_deadline, "replacement reader stuck");
        std::thread::sleep(Duration::from_millis(20));
    }
    run(
        &h,
        &[
            "cancel",
            anchor["id"].as_str().unwrap(),
            "--generation",
            "1",
        ],
    )?;
    writer_lock.unlock()?;
    drop(writer_lock);
    Ok(())
}
