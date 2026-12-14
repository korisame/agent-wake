//! No client profile, network or message content. All data is synthetic.
mod support;
use agent_wake::sources::App;
use anyhow::Result;
use rusqlite::Connection;
use serde_json::json;
use std::path::Path;
use support::{command, first, run};

fn index(home: &Path) -> Result<Connection> {
    let file = App::Beeper.db(home);
    std::fs::create_dir_all(file.parent().unwrap())?;
    let db = Connection::open(file)?;
    db.execute_batch(r#"PRAGMA journal_mode=WAL;
        CREATE TABLE threads(threadID TEXT PRIMARY KEY,accountID TEXT,thread JSON);
        INSERT INTO threads VALUES
        ('initial','example','{"extra":{"bridge":{"channel":{"com.beeper.message_request":true}}}}'),
        ('chat','example','{"extra":{"bridge":{"channel":{}}}}'),
        ('other','different','{"extra":{"bridge":{"channel":{"com.beeper.message_request":true}}}}');
        CREATE TABLE mx_room_messages(id INTEGER PRIMARY KEY,roomID TEXT,eventID TEXT UNIQUE,
        type TEXT DEFAULT 'TEXT',timestamp INTEGER DEFAULT 100000, isSentByMe INTEGER DEFAULT 0,
        isDeleted INTEGER DEFAULT 0, isDetached INTEGER DEFAULT 0);
        INSERT INTO mx_room_messages(roomID,eventID) VALUES('initial','start'),('other','foreign');"#)?;
    Ok(db)
}

#[test]
fn inspect_is_scoped_read_only_and_never_registers() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let db = index(h)?;
    let args = ["beeper-requests", "--account", "example"];
    let report = run(h, &args)?;
    assert_eq!(report["pending_chats"], json!([1]));
    assert_eq!(report["matches"], json!([]));
    assert_eq!(report["hidden_distinguishable"], false);
    let replay = run(
        h,
        &["beeper-requests", "--account", "example", "--after", "0"],
    )?;
    assert_eq!(replay["matches"], json!([{"message_id":1,"chat_id":1}]));
    assert!(run(h, &["beeper-requests", "--account", "unknown"]).is_err());
    assert!(
        run(
            h,
            &["beeper-requests", "--account", "example", "--after", "3"]
        )
        .is_err()
    );
    db.execute_batch("UPDATE threads SET thread='{}' WHERE accountID='example'")?;
    assert!(run(h, &args).is_err());
    assert!(!h.join("Library/Application Support/Agent Wake").exists());
    Ok(())
}

#[test]
fn foreground_catches_a_delayed_flag_without_a_saved_watch() -> Result<()> {
    use std::process::Stdio;
    let d = tempfile::tempdir()?;
    let h = d.path();
    let db = index(h)?;
    // The explicit floor makes the result independent of child startup time.
    let child = command(
        h,
        &[
            "beeper-requests",
            "--account",
            "example",
            "--after",
            "2",
            "--wait",
            "5",
        ],
    )
    .stdout(Stdio::piped())
    .spawn()?;
    db.execute_batch("INSERT INTO mx_room_messages(roomID,eventID) VALUES('chat','new')")?;
    db.execute_batch("UPDATE threads SET thread=(SELECT thread FROM threads WHERE threadID='initial') WHERE threadID='chat'")?;
    let result = child.wait_with_output()?;
    assert!(result.status.success());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(report["matches"], json!([{"message_id":3,"chat_id":2}]));
    assert!(!h.join("Library/Application Support/Agent Wake").exists());
    Ok(())
}

// pgrep checks only the lifetime of the real desktop client. The isolated
// listener and all source reads use the temporary directory above.
#[test]
#[ignore = "requires exactly one running Beeper Desktop process on macOS"]
fn interrupted_foreground_reader_releases_its_own_lifecycle_hook() -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        io::{BufRead, BufReader},
        os::unix::fs::PermissionsExt,
        process::Stdio,
    };
    let d = tempfile::tempdir()?;
    let h = d.path().canonicalize()?;
    let _db = index(&h)?;
    let folder = h.join("Library/Application Support/Agent Wake");
    fs::create_dir_all(&folder)?;
    // Exercise the existing Python lifecycle protocol with a fixture only.
    let body = b"import sys\nif sys.argv[1] == 'begin': print('cafe')\nelif sys.argv[1:] == ['end', 'cafe']: open('released', 'x').close()\nelse: sys.exit(1)\n";
    let script = h.join("hook.py");
    fs::write(&script, body)?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o600))?;
    let config = folder.join("beeper-lifecycle.json");
    fs::write(
        &config,
        serde_json::to_vec(&json!({"script":script,"sha256":hex::encode(Sha256::digest(body))}))?,
    )?;
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600))?;
    let mut child = command(
        &h,
        &[
            "listen",
            "--ready",
            "--timeout",
            "5",
            "beeper-requests",
            "--account",
            "example",
        ],
    )
    .stdout(Stdio::piped())
    .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let ready = lines.next().expect("subscription")?;
    assert!(ready.contains("listening"));
    assert!(!h.join("released").exists());
    // SAFETY: signal only the live positive PID of this unreaped child.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    assert_eq!(child.wait()?.code(), Some(130));
    assert!(h.join("released").is_file());
    assert!(lines.next().is_none());
    Ok(())
}

#[test]
#[ignore = "requires exactly one running Beeper Desktop process on macOS"]
fn isolated_service_reuses_one_registration_and_catches_up_on_rearm() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let db = index(h)?;
    let (_svc, anchor) = first(h, &["watch", "--target", "wait", "signal", "hold"])?;
    let args = [
        "watch",
        "--target",
        "wait",
        "--after",
        "2",
        "beeper-requests",
        "--account",
        "example",
    ];
    let arm = run(h, &args)?;
    let id = arm["id"].as_str().unwrap();
    assert_eq!(run(h, &args)?["id"], id);
    db.execute_batch("INSERT INTO mx_room_messages(roomID,eventID) VALUES ('other','unrelated'),('chat','deferred'),('initial','first')")?;
    assert_eq!(
        run(h, &["await", id, "--generation", "1", "--timeout", "8"])?["state"],
        "matched"
    );
    assert_eq!(run(h, &["show", id])?["cursor"]["matches"], json!([5]));
    db.execute_batch("UPDATE threads SET thread=(SELECT thread FROM threads WHERE threadID='initial') WHERE threadID='chat'")?;
    run(h, &["rearm", id, "--generation", "1"])?;
    assert_eq!(
        run(h, &["await", id, "--generation", "2", "--timeout", "8"])?["state"],
        "matched"
    );
    assert_eq!(run(h, &["show", id])?["cursor"]["matches"], json!([4]));
    assert!(run(h, &["cancel", id, "--generation", "1"]).is_err());
    run(h, &["cancel", id, "--generation", "2"])?;
    assert!(run(h, &["show", id]).is_err());
    run(
        h,
        &[
            "cancel",
            anchor["id"].as_str().unwrap(),
            "--generation",
            "1",
        ],
    )?;
    Ok(())
}
