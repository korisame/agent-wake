// Synthetic metadata only. No chat bodies or running client required.
use agent_wake::{
    sources::{Cursor, Source},
    whatsapp,
};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde_json::json;
use std::{fs, os::unix::fs::symlink, path::Path};
use support::{command, first, run};
mod support;
const PHONE: &str = "12025550123";
const ROOT: &str = "Library/Group Containers/group.net.whatsapp.WhatsApp.shared";
fn seed(h: &Path, lid: bool) -> Result<Connection> {
    let dir = h.join(ROOT);
    fs::create_dir_all(&dir)?;
    let db = Connection::open(dir.join("ChatStorage.sqlite"))?;
    db.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE Z_PRIMARYKEY(Z_NAME TEXT PRIMARY KEY,Z_MAX INTEGER);
        INSERT INTO Z_PRIMARYKEY VALUES('WAMessage',0);
        CREATE TABLE ZWACHATSESSION(Z_PK INTEGER PRIMARY KEY,ZCONTACTJID TEXT,ZSESSIONTYPE INTEGER DEFAULT 0,ZREMOVED INTEGER DEFAULT 0,ZHIDDEN INTEGER DEFAULT 0);
        CREATE TABLE ZWAMESSAGE(Z_PK INTEGER PRIMARY KEY,ZSTANZAID TEXT,ZMESSAGETYPE INTEGER DEFAULT 0,ZMESSAGEDATE REAL DEFAULT 1900000000,ZCHATSESSION INTEGER DEFAULT 1,ZISFROMME INTEGER DEFAULT 0,ZFROMJID TEXT DEFAULT '12025550123@s.whatsapp.net');
        CREATE TRIGGER track AFTER INSERT ON ZWAMESSAGE BEGIN UPDATE Z_PRIMARYKEY SET Z_MAX=NEW.Z_PK; END;
        INSERT INTO ZWACHATSESSION(ZCONTACTJID) VALUES ('12025550123@s.whatsapp.net'),('12025550124@s.whatsapp.net');
        INSERT INTO ZWAMESSAGE(ZSTANZAID) VALUES('previous');")?;
    if lid {
        let contacts = Connection::open(dir.join("ContactsV2.sqlite"))?;
        contacts.execute_batch(
            "CREATE TABLE ZWAADDRESSBOOKCONTACT(ZPHONENUMBER TEXT,ZLID TEXT);
            INSERT INTO ZWAADDRESSBOOKCONTACT VALUES('+12025550123','2025550123@lid');",
        )?;
        db.execute_batch("UPDATE ZWACHATSESSION SET ZCONTACTJID='2025550123@lid' WHERE Z_PK=1;")?;
    }
    Ok(db)
}
fn check(h: &Path, cur: &mut Cursor) -> Result<bool> {
    whatsapp::check(h, &cur.stamp.clone(), cur, 1_790_000_000)
}
#[test]
fn local_id_is_exact_and_protected_from_substitution() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let db = seed(h, true)?;
    let mut c = whatsapp::snapshot(h, &format!("+{PHONE}"), None)?;
    ensure!(c.position == 1 && !check(h, &mut c)?);
    db.execute_batch("INSERT INTO ZWAMESSAGE(ZSTANZAID,ZFROMJID,ZCHATSESSION,ZISFROMME,ZMESSAGETYPE) VALUES
        ('out','2025550123@lid',1,1,0), ('other','2025550123@lid',2,0,0), ('unbound','wrong@lid',1,0,0), ('admin','2025550123@lid',1,0,10);
        INSERT INTO ZWAMESSAGE(ZSTANZAID,ZMESSAGEDATE,ZFROMJID) VALUES('old',100,'2025550123@lid');")?;
    ensure!(!check(h, &mut c)?);
    db.execute_batch("INSERT INTO ZWAMESSAGE(ZSTANZAID,ZFROMJID,ZMESSAGETYPE) VALUES
      ('test-incoming','2025550123@lid',0),('test-incoming','2025550123@lid',0),('test-file','2025550123@lid',1);")?;
    ensure!(check(h, &mut c)? && c.matches == [7, 9] && c.position == 9);
    let state = serde_json::to_string(&c)?;
    ensure!(!state.contains(PHONE) && !state.contains("@lid") && !state.contains("test-"));
    db.execute_batch("UPDATE ZWACHATSESSION SET ZHIDDEN=1 WHERE Z_PK=1")?;
    ensure!(check(h, &mut c).is_err() && whatsapp::snapshot(h, PHONE, None).is_err());
    db.execute_batch("UPDATE ZWACHATSESSION SET ZHIDDEN=0 WHERE Z_PK=1;INSERT INTO ZWACHATSESSION(ZCONTACTJID) VALUES('12025550123@s.whatsapp.net')")?;
    ensure!(whatsapp::snapshot(h, PHONE, None).is_err());
    db.execute_batch("UPDATE ZWACHATSESSION SET ZCONTACTJID='changed@lid' WHERE Z_PK=1")?;
    ensure!(check(h, &mut c).is_err());
    Ok(())
}
#[test]
fn substituted_index_and_invalid_selectors_do_not_match() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    for value in [
        "",
        "+39",
        "123456@lid",
        "0012345678",
        "name",
        "12 345678",
        "1234567890123456",
    ] {
        ensure!(
            Source::Whatsapp {
                chat_key: value.into()
            }
            .normalize()
            .is_err()
        );
    }
    let db = seed(h, false)?;
    let mut c = whatsapp::snapshot(h, PHONE, None)?;
    ensure!(whatsapp::snapshot(h, PHONE, Some(3)).is_err());
    db.execute_batch("UPDATE Z_PRIMARYKEY SET Z_MAX=0")?;
    ensure!(check(h, &mut c).is_err());
    drop(db);
    fs::rename(h.join(ROOT), h.join("old"))?;
    let _db = seed(h, false)?;
    ensure!(check(h, &mut c).is_err());
    fs::rename(h.join(ROOT), h.join("replacement"))?;
    symlink(h.join("old"), h.join(ROOT))?;
    ensure!(whatsapp::snapshot(h, PHONE, None).is_err());
    Ok(())
}
#[test]
fn per_message_survives_rearm_and_stops_at_limit_without_beeper() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let db = seed(h, false)?;
    let (_svc, _anchor) = first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    ensure!(run(h, &["mark", "whatsapp"])? == json!(1));
    db.execute_batch("INSERT INTO ZWAMESSAGE(ZSTANZAID,ZISFROMME) VALUES ('outbound',1);")?;
    let args = [
        "watch",
        "--target",
        "wait",
        "--stop-after",
        "2",
        "--after",
        "1",
        "whatsapp",
        "--phone",
        PHONE,
    ];
    let registration = run(h, &args)?;
    let id = registration["id"].as_str().unwrap();
    ensure!(run(h, &args)?["id"] == id);
    let shown = run(h, &["show", id])?;
    ensure!(!shown.to_string().contains(PHONE));
    db.execute_batch("INSERT INTO ZWAMESSAGE(ZSTANZAID) VALUES('one'),('two'),('three')")?;
    ensure!(run(h, &["await", id, "--generation", "1", "--timeout", "8"])?["state"] == "matched");
    ensure!(run(h, &["show", id])?["cursor"]["matches"] == json!([3]));
    run(h, &["rearm", id, "--generation", "1"])?;
    ensure!(run(h, &["show", id])?["cursor"]["matches"] == json!([4]));
    run(h, &["rearm", id, "--generation", "2"])?;
    ensure!(!command(h, &["show", id]).output()?.status.success());
    ensure!(!h.join("Library/Application Support/BeeperTexts").exists());
    Ok(())
}

#[test]
fn key_reservation_out_of_order_saves_and_withdrawals_never_replay_history() -> Result<()> {
    let d = tempfile::tempdir()?;
    let home = d.path();
    let db = seed(home, false)?;
    let mut c = whatsapp::snapshot(home, PHONE, None)?;
    db.execute_batch("DROP TRIGGER track; UPDATE Z_PRIMARYKEY SET Z_MAX=8")?;
    ensure!(whatsapp::mark(home)? == 1 && !check(home, &mut c)? && c.position == 1);
    let after_reservation = whatsapp::snapshot(home, PHONE, None)?;
    ensure!(after_reservation.position == 1);
    db.execute_batch("INSERT INTO ZWAMESSAGE(Z_PK,ZSTANZAID) VALUES (5,'newer')")?;
    ensure!(check(home, &mut c)? && c.matches == [5] && c.position == 5);
    let mut fresh = whatsapp::snapshot(home, PHONE, None)?;
    db.execute_batch("INSERT INTO ZWAMESSAGE(Z_PK,ZSTANZAID) VALUES (3,'late')")?;
    ensure!(check(home, &mut c)? && c.matches == [3] && c.position == 5);
    ensure!(!check(home, &mut fresh)?);
    db.execute_batch("DELETE FROM ZWAMESSAGE WHERE Z_PK=5")?;
    ensure!(!check(home, &mut c)? && c.position == 5);
    db.execute_batch("INSERT INTO ZWAMESSAGE(Z_PK,ZSTANZAID) VALUES (7,'newer'),(8,'final')")?;
    ensure!(check(home, &mut c)? && c.matches == [8]);
    ensure!(!check(home, &mut c)?);
    let output = command(
        home,
        &["listen", "--timeout", "2", "--after", "7", "whatsapp"],
    )
    .env("AGENT_WAKE_WHATSAPP_PHONE", PHONE)
    .output()?;
    ensure!(
        output.status.success()
            && serde_json::from_slice::<serde_json::Value>(&output.stdout)?
                == json!({"state":"matched","source":"whatsapp","matches":1})
    );
    ensure!(!home.join("Library/Application Support/Agent Wake").exists());
    Ok(())
}

#[test]
fn replayed_whatsapp_page_cannot_block_a_new_message() -> Result<()> {
    let d = tempfile::tempdir()?;
    let home = d.path();
    let db = seed(home, false)?;
    let mut c = whatsapp::snapshot(home, PHONE, None)?;
    db.execute_batch("INSERT INTO ZWAMESSAGE(ZSTANZAID) VALUES ('copy')")?;
    ensure!(check(home, &mut c)?);
    db.execute_batch(
        "WITH RECURSIVE p(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM p WHERE x<280)
        INSERT INTO ZWAMESSAGE(ZSTANZAID) SELECT 'copy' FROM p;
        INSERT INTO ZWAMESSAGE(ZSTANZAID) VALUES ('last')",
    )?;
    ensure!(check(home, &mut c)? && c.matches == [283]);
    ensure!(!check(home, &mut c)?);
    Ok(())
}

#[test]
fn a_two_stage_incoming_row_matches_only_after_the_peer_is_known() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let db = seed(h, false)?;
    let mut c = whatsapp::snapshot(h, PHONE, None)?;
    db.execute_batch(
        "INSERT INTO ZWAMESSAGE(ZSTANZAID,ZCHATSESSION,ZFROMJID)
        VALUES('arriving',NULL,NULL);",
    )?;
    ensure!(!check(h, &mut c)? && c.position == 2);
    let mut reopened: Cursor = serde_json::from_slice(&serde_json::to_vec(&c)?)?;
    db.execute_batch(
        "UPDATE ZWAMESSAGE SET ZCHATSESSION=1,ZFROMJID='12025550123@s.whatsapp.net'
        WHERE ZSTANZAID='arriving';",
    )?;
    ensure!(check(h, &mut reopened)? && reopened.matches == [2]);
    ensure!(!check(h, &mut reopened)?);
    Ok(())
}

#[test]
fn listen_ready_drains_over_128_unmatched_rows_before_blocking() -> Result<()> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let d = tempfile::tempdir()?;
    let h = d.path();
    let db = seed(h, false)?;
    // Seed 140 non-matching (outgoing) rows after row 1, then verify listen
    // --ready --after 1 drains them before reporting listening and matches
    // immediately on a subsequent inbound message.
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<140)
         INSERT INTO ZWAMESSAGE(ZSTANZAID,ZISFROMME) SELECT 'out-'||i, 1 FROM n;",
    )?;
    let mut child = command(
        h,
        &[
            "listen",
            "--ready",
            "--after",
            "1",
            "--timeout",
            "6",
            "whatsapp",
            "--phone",
            PHONE,
        ],
    )
    .stdout(Stdio::piped())
    .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let ready: serde_json::Value = serde_json::from_str(&lines.next().unwrap()?)?;
    assert_eq!(ready["state"], "listening");
    let start = std::time::Instant::now();
    db.execute_batch("INSERT INTO ZWAMESSAGE(ZSTANZAID,ZISFROMME) VALUES('inbound-after-140',0);")?;
    let matched: serde_json::Value = serde_json::from_str(&lines.next().unwrap()?)?;
    assert_eq!(matched["state"], "matched");
    assert_eq!(matched["matches"], 1);
    assert!(child.wait()?.success());
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
    Ok(())
}

#[test]
fn listen_returns_matched_when_commit_finishes_past_deadline() -> Result<()> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let d = tempfile::tempdir()?;
    let h = d.path();
    let db = seed(h, false)?;
    // Use DELETE journal mode so BEGIN EXCLUSIVE blocks readers in busy_timeout
    // while creating the rollback journal wakes listen's kqueue immediately.
    db.execute_batch("PRAGMA journal_mode=DELETE;")?;
    let mut child = command(
        h,
        &[
            "listen",
            "--ready",
            "--timeout",
            "1",
            "whatsapp",
            "--phone",
            PHONE,
        ],
    )
    .stdout(Stdio::piped())
    .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let ready: serde_json::Value = serde_json::from_str(&lines.next().unwrap()?)?;
    assert_eq!(ready["state"], "listening");
    let started = Instant::now();
    std::thread::sleep(Duration::from_millis(150));
    db.execute_batch(
        "BEGIN EXCLUSIVE; INSERT INTO ZWAMESSAGE(ZSTANZAID,ZISFROMME) VALUES('deadline-tie',0);",
    )?;
    // Hold the exclusive lock strictly past the 1-second listen deadline so
    // source.check() completes after Instant::now() >= deadline with matched == true.
    let hold_until = started + Duration::from_millis(1150);
    if let Some(left) = hold_until.checked_duration_since(Instant::now()) {
        std::thread::sleep(left);
    }
    db.execute_batch("COMMIT;")?;
    let matched: serde_json::Value = serde_json::from_str(&lines.next().unwrap()?)?;
    assert_eq!(matched["state"], "matched");
    assert_eq!(matched["matches"], 1);
    assert!(child.wait()?.success());
    assert!(started.elapsed() >= Duration::from_secs(1));
    Ok(())
}
