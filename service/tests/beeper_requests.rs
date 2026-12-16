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

// The desktop may hold a skill submission until the foreground turn exits.
// Simulate the state transitions without contacting a real agent or app.
const SESSION: &str = "00000000-0000-4000-8000-000000000011";
const CHAT: &str = "00000000-0000-4000-8000-000000000012";
const SECOND: &str = "00000000-0000-4000-8000-000000000013";

fn save_chat(home: &Path, id: &str, phase: &str) -> Result<()> {
    use std::fs;
    let root = home.join("Library/Application Support/Agent Wake");
    let guard = fs::File::open(root.join("state.lock"))?;
    guard.lock()?;
    let armed = phase == "armed";
    let job = json!({
        "id":id,"session":SESSION,"target":"codex","cwd":home,
        "source":{"kind":"beeper","account":"example","chat":id},
        "cursor":{"position":7,"binding":id,"stamp":"","matches":if phase=="queued"{vec![7]}else{vec![]}},
        "since":0,"phase":phase,"emitted":!armed,"generation":2,"worker":0,
        "changed":1,"attempts":0,"retry":0
    });
    let file = tempfile::NamedTempFile::new_in(&root)?;
    serde_json::to_writer(file.as_file(), &job)?;
    let pending = root.join("pending").join(id);
    if armed {
        file.persist(pending)?;
    } else {
        file.persist(root.join("results").join(id))?;
        if pending.exists() {
            fs::remove_file(pending)?;
        }
    }
    guard.unlock()?;
    Ok(())
}

#[test]
fn foreground_yields_on_a_queued_reply_without_consuming_it() -> Result<()> {
    use std::process::Stdio;
    let d = tempfile::tempdir()?;
    let h = d.path();
    run(h, &["list"])?;
    let _db = index(h)?;
    save_chat(h, CHAT, "armed")?;
    save_chat(h, SECOND, "armed")?;
    let args = [
        "beeper-requests",
        "--account",
        "example",
        "--wait",
        "8",
        "--yield-to-reply",
        &format!("{CHAT}@2"),
        "--yield-to-reply",
        &format!("{SECOND}@2"),
    ];
    let start = std::time::Instant::now();
    let child = command(h, &args)
        .env("CODEX_THREAD_ID", SESSION)
        .stdout(Stdio::piped())
        .spawn()?;
    // No Beeper writes. The selected watch's atomic commit is the only wake.
    std::thread::sleep(std::time::Duration::from_millis(120));
    save_chat(h, SECOND, "queued")?;
    let out = child.wait_with_output()?;
    assert!(
        start.elapsed() < std::time::Duration::from_secs(6),
        "wait reached its deadline"
    );
    assert!(out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(report["queued_reply_slots"], json!([2]));
    assert_eq!(report["matches"], json!([]));
    assert_eq!(report["pending_chats"], json!([1]));
    assert!(!String::from_utf8_lossy(&out.stdout).contains(SECOND));
    assert_eq!(run(h, &["show", SECOND])?["phase"], "queued");
    assert_eq!(run(h, &["show", CHAT])?["phase"], "armed");

    // A pre-existing queue item and a request can both be ready.
    let both = command(h, &args)
        .env("CODEX_THREAD_ID", SESSION)
        .args(["--after", "0"])
        .output()?;
    assert!(both.status.success());
    let report: serde_json::Value = serde_json::from_slice(&both.stdout)?;
    assert_eq!(report["queued_reply_slots"], json!([2]));
    assert_eq!(report["matches"], json!([{"message_id":1,"chat_id":1}]));
    Ok(())
}

#[test]
fn foreground_refuses_wrong_session_account_or_generation_and_ignores_expiry() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    run(h, &["list"])?;
    let _db = index(h)?;
    save_chat(h, CHAT, "queued")?;
    save_chat(h, SECOND, "expired")?;
    let selected = format!("{CHAT}@2");
    let expired = format!("{SECOND}@2");
    let inspect = |account: &str, reference: &str| {
        let mut cmd = command(
            h,
            &[
                "beeper-requests",
                "--account",
                account,
                "--wait",
                "2",
                "--after",
                "0",
                "--yield-to-reply",
                reference,
            ],
        );
        cmd.env("CODEX_THREAD_ID", SESSION);
        cmd
    };
    for wrong in [
        format!("{CHAT}@1"),
        format!("{CHAT}@0"),
        format!("{SESSION}@2"),
    ] {
        assert!(!inspect("example", &wrong).output()?.status.success());
    }
    assert!(!inspect("different", &selected).output()?.status.success());
    assert!(
        !inspect("example", &selected)
            .env_remove("CODEX_THREAD_ID")
            .output()?
            .status
            .success()
    );
    assert!(
        !inspect("example", &selected)
            .env("CODEX_THREAD_ID", SECOND)
            .output()?
            .status
            .success()
    );
    assert!(
        !inspect("example", &selected)
            .args(["--yield-to-reply", &selected])
            .output()?
            .status
            .success()
    );
    let out = inspect("example", &expired).output()?;
    assert!(out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert!(report.get("queued_reply_slots").is_none());
    assert_eq!(report["matches"], json!([{"message_id":1,"chat_id":1}]));
    assert_eq!(run(h, &["show", CHAT])?["generation"], 2);
    Ok(())
}

#[test]
fn foreground_does_not_follow_a_replacement_generation() -> Result<()> {
    use std::{fs, process::Stdio, time::Duration};
    let d = tempfile::tempdir()?;
    let h = d.path();
    run(h, &["list"])?;
    let _db = index(h)?;
    save_chat(h, CHAT, "armed")?;
    let child = command(
        h,
        &[
            "beeper-requests",
            "--account",
            "example",
            "--wait",
            "8",
            "--yield-to-reply",
            &format!("{CHAT}@2"),
        ],
    )
    .env("CODEX_THREAD_ID", SESSION)
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()?;
    std::thread::sleep(Duration::from_millis(120));
    let root = h.join("Library/Application Support/Agent Wake");
    let path = root.join("pending").join(CHAT);
    {
        let guard = fs::File::open(root.join("state.lock"))?;
        guard.lock()?;
        let mut job: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        job["generation"] = json!(3);
        let file = tempfile::NamedTempFile::new_in(&root)?;
        serde_json::to_writer(file.as_file(), &job)?;
        file.persist(&path)?;
        guard.unlock()?;
    }
    let out = child.wait_with_output()?;
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("generation"));
    assert_eq!(run(h, &["show", CHAT])?["generation"], 3);
    Ok(())
}

#[test]
fn foreground_drains_over_128_unmatched_and_paged_rows_without_waiting() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let db = index(h)?;
    // Insert >128 unrelated rows followed by a fresh request match so paging
    // and cursor advancement must drain immediately without blocking on --wait.
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<150)
         INSERT INTO mx_room_messages(roomID,eventID) SELECT 'other', 'unmatched-'||i FROM n;
         INSERT INTO mx_room_messages(roomID,eventID) VALUES ('initial', 'fresh-after-page');",
    )?;
    let start = std::time::Instant::now();
    let report = run(
        h,
        &[
            "beeper-requests",
            "--account",
            "example",
            "--after",
            "2",
            "--wait",
            "8",
        ],
    )?;
    assert!(
        start.elapsed() < std::time::Duration::from_secs(3),
        "foreground wait did not drain immediately ({:?})",
        start.elapsed()
    );
    assert_eq!(
        report["matches"],
        json!([{"message_id": 153, "chat_id": 1}])
    );
    Ok(())
}
