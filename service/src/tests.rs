use super::*;
use rusqlite::Connection;
use std::io::Write;
use tempfile::tempdir;

fn index(home: &Path, app: App) -> Result<Connection> {
    let path = app.db(home);
    fs::create_dir_all(path.parent().unwrap())?;
    let db = Connection::open(path)?;
    db.execute_batch("PRAGMA journal_mode=WAL;PRAGMA wal_autocheckpoint=0;")?;
    Ok(db)
}
#[test]
fn beeper_filters_and_observes_wal_without_reading_bodies() -> Result<()> {
    let d = tempdir()?;
    let home = d.path();
    let db = index(home, App::Beeper)?;
    db.execute_batch("CREATE TABLE threads(threadID TEXT,accountID TEXT);
 INSERT INTO threads VALUES('room','account'),('elsewhere','other');
 CREATE TABLE mx_room_messages(id INTEGER PRIMARY KEY,roomID TEXT,eventID TEXT,senderContactID TEXT,isSentByMe INTEGER DEFAULT 0,isDeleted INTEGER DEFAULT 0,isDetached INTEGER DEFAULT 0,timestamp INTEGER DEFAULT 100000,type TEXT DEFAULT 'TEXT');
 INSERT INTO mx_room_messages(roomID,eventID,senderContactID) VALUES ('room','old','peer');")?;
    let src = Source::Beeper {
        account: "account".into(),
        chat: "1".into(),
        sender: Some("peer".into()),
    };
    let mut cur = src.snapshot(home, None)?;
    let wrong = Source::Beeper {
        account: "other".into(),
        chat: "1".into(),
        sender: None,
    };
    assert!(wrong.snapshot(home, None).is_err());
    let mut ev = Events::new()?;
    src.subscribe(home, &cur, &mut ev)?;
    db.execute_batch("INSERT INTO mx_room_messages(roomID,eventID,senderContactID,isSentByMe,isDeleted,isDetached,timestamp,type) VALUES
 ('room','own','peer',1,0,0,100000,'TEXT'),('room','deleted','peer',0,1,0,100000,'TEXT'),('room','detached','peer',0,0,1,100000,'TEXT'),('room','reaction','peer',0,0,0,100000,'REACTION'),('room','history','peer',0,0,0,1000,'TEXT'),('elsewhere','other-room','peer',0,0,0,100000,'TEXT'),('room','other-sender','other',0,0,0,100000,'TEXT');")?;
    assert!(ev.wait(Duration::from_secs(2))?);
    assert!(!src.check(home, &mut cur, 90, false)?);
    let mut ev = Events::new()?;
    src.subscribe(home, &cur, &mut ev)?;
    db.execute_batch("INSERT INTO mx_room_messages(roomID,eventID,senderContactID,type) VALUES ('room','reply','peer','VOICE');")?;
    assert!(ev.wait(Duration::from_secs(2))?);
    assert!(src.check(home, &mut cur, 90, false)?);
    assert!(!src.check(home, &mut cur, 90, false)?);
    db.execute_batch("INSERT INTO mx_room_messages(roomID,eventID,senderContactID) VALUES ('room','reply','peer');")?;
    assert!(!src.check(home, &mut cur, 90, false)?);
    db.execute_batch("UPDATE threads SET accountID='other'")?;
    assert!(src.check(home, &mut cur, 90, false).is_err());
    Ok(())
}

#[test]
fn beeper_requests_match_only_inbound_rows_in_the_bound_queue() -> Result<()> {
    let d = tempdir()?;
    let h = d.path();
    let db = request_index(h)?;
    let source = requests("work");
    assert!(requests("missing").snapshot(h, None).is_err());
    for input in ["", "*", "work?", " work", "work\n"] {
        assert!(requests(input).normalize().is_err());
    }
    let mut cur = source.snapshot(h, None)?;
    assert_eq!(cur.position, 1);
    assert!(!source.check(h, &mut cur, 90, false)?);
    let mut events = Events::new()?;
    source.subscribe(h, &cur, &mut events)?;
    db.execute_batch(
        "INSERT INTO mx_room_messages(roomID,eventID,isSentByMe,isDeleted,isDetached,timestamp,type) VALUES
           ('pending','own',1,0,0,100000,'TEXT'),
           ('pending','removed',0,1,0,100000,'TEXT'),
           ('pending','detached',0,0,1,100000,'TEXT'),
           ('pending','reaction',0,0,0,100000,'REACTION'),
           ('pending','service',0,0,0,100000,'HIDDEN'),
           ('pending','old',0,0,0,100,'TEXT'),
           ('foreign','unrelated',0,0,0,100000,'TEXT'),
           ('ordinary','normal',0,0,0,100000,'TEXT');
         INSERT INTO threads SELECT 'fresh',accountID,thread FROM threads WHERE threadID='pending';
         INSERT INTO mx_room_messages(roomID,eventID,type) VALUES('fresh','arrival','IMAGE');"
    )?;
    assert!(events.wait(Duration::from_secs(2))?);
    assert!(source.check(h, &mut cur, 90, false)?);
    assert_eq!(cur.matches, [10]);
    db.execute_batch("INSERT INTO mx_room_messages(roomID,eventID) VALUES ('fresh','arrival')")?;
    assert!(!source.check(h, &mut cur, 90, false)?);
    let data = serde_json::to_string(&cur)?;
    for text in ["arrival", "fresh", "foreign", "private-body"] {
        assert!(!data.contains(text));
    }
    db.execute_batch("UPDATE threads SET thread=json_set(thread,'$.extra.bridge.channel.\"fi.mau.receiver\"','replacement') WHERE accountID='work'")?;
    assert!(source.check(h, &mut cur, 90, false).is_err());
    Ok(())
}

fn request_index(home: &Path) -> Result<Connection> {
    let db = index(home, App::Beeper)?;
    db.execute_batch(r#"CREATE TABLE threads(threadID TEXT PRIMARY KEY, accountID TEXT, thread JSON);
      INSERT INTO threads VALUES
      ('pending','work','{"extra":{"bridge":{"channel":{"fi.mau.receiver":"account-a","com.beeper.message_request":true}}}}'),
      ('foreign','other','{"extra":{"bridge":{"channel":{"fi.mau.receiver":"account-b","com.beeper.message_request":true}}}}'),
      ('ordinary','work','{"features":{"message_request":true},"extra":{"bridge":{"channel":{"fi.mau.receiver":"account-a","com.beeper.message_request":false}}}}');
      CREATE TABLE mx_room_messages(id INTEGER PRIMARY KEY, roomID TEXT, eventID TEXT, isSentByMe INTEGER DEFAULT 0,
        isDeleted INTEGER DEFAULT 0,isDetached INTEGER DEFAULT 0,timestamp INTEGER DEFAULT 100000,
        type TEXT DEFAULT 'TEXT', message TEXT DEFAULT 'private-body');
      INSERT INTO mx_room_messages(roomID,eventID) VALUES('pending','existing');"#)?;
    Ok(db)
}

fn requests(id: &str) -> Source {
    Source::BeeperRequests { account: id.into() }
}

#[test]
fn request_flag_can_follow_a_newer_message_and_restart() -> Result<()> {
    let d = tempdir()?;
    let h = d.path();
    let db = request_index(h)?;
    let store = Store::new(h.to_owned())?;
    let mut job = local_signal(h, "requests");
    job.source = requests("work");
    job.cursor = job.source.snapshot(h, None)?;
    let mut other = job.clone();
    assert!(job.overlaps(&other));
    other.source = requests("other");
    assert!(!job.overlaps(&other));
    other.source = Source::Beeper {
        account: "work".into(),
        chat: "ordinary".into(),
        sender: None,
    };
    assert!(!job.overlaps(&other));
    db.execute_batch("INSERT INTO mx_room_messages(roomID,eventID) VALUES ('ordinary','late'),('pending','immediate')")?;
    assert!(job.source.check(h, &mut job.cursor, 0, false)?);
    assert_eq!(job.cursor.matches, [3]);
    job.phase = Phase::Matched;
    store.save(&job)?;
    let mut ev = Events::new()?;
    job.source.subscribe(h, &job.cursor, &mut ev)?;
    db.execute_batch("UPDATE threads SET thread=(SELECT thread FROM threads WHERE threadID='pending') WHERE threadID='ordinary'")?;
    assert!(ev.wait(Duration::from_secs(2))?);
    let fresh = Store::new(h.to_owned())?;
    let mut next = fresh.get(&job.id)?;
    fresh.rearm(&mut next)?;
    assert!(next.source.check(h, &mut next.cursor, 0, false)?);
    assert_eq!(next.cursor.position, 3);
    assert_eq!(next.cursor.matches, [2]);
    assert!(!next.source.check(h, &mut next.cursor, 0, false)?);
    db.execute_batch("UPDATE threads SET thread=json_remove(thread,'$.extra.bridge.channel.\"com.beeper.message_request\"') WHERE threadID='ordinary';
        INSERT INTO mx_room_messages(roomID,eventID) VALUES('ordinary','accepted')")?;
    assert!(!next.source.check(h, &mut next.cursor, 0, false)?);
    next.phase = Phase::Matched;
    fresh.save(&next)?;
    assert!(
        fresh
            .close(&job.id, Some(1), dashboard::Action::Stopped)
            .is_err()
    );
    fresh.close(&job.id, Some(2), dashboard::Action::Stopped)?;
    assert!(fresh.get(&job.id).is_err());
    Ok(())
}

#[test]
fn new_pending_room_can_precede_its_first_readable_message() -> Result<()> {
    let d = tempdir()?;
    let h = d.path();
    let db = request_index(h)?;
    db.execute_batch("INSERT INTO threads SELECT 'old-empty',accountID,thread FROM threads WHERE threadID='pending';")?;
    let src = requests("work");
    let mut c = src.snapshot(h, None)?;
    let mut counted = c.clone();
    counted.requests.as_mut().unwrap().messages_only = true;
    assert!(!src.check(h, &mut c, 0, false)?);
    db.execute_batch("INSERT INTO threads SELECT 'new-empty',accountID,thread FROM threads WHERE threadID='pending';
        INSERT INTO mx_room_messages(roomID,eventID,type) VALUES ('new-empty','placeholder','NOTICE');")?;
    assert!(src.check(h, &mut c, 0, false)?);
    assert_eq!(c.requests.as_ref().unwrap().pending_without_message, [5]);
    assert!(c.matches.is_empty());
    assert!(!src.check(h, &mut counted, 0, false)?);
    assert!(!src.check(h, &mut c, 0, false)?);
    db.execute_batch(
        "INSERT INTO mx_room_messages(roomID,eventID) VALUES ('new-empty','visible')",
    )?;
    for cursor in [&mut c, &mut counted] {
        assert!(src.check(h, cursor, 0, false)?);
        assert_eq!(cursor.matches, [3]);
        assert!(
            cursor
                .requests
                .as_ref()
                .unwrap()
                .pending_without_message
                .is_empty()
        );
        assert!(!src.check(h, cursor, 0, false)?);
    }
    Ok(())
}

#[test]
fn request_paging_catches_up_across_rooms_and_rejects_reset() -> Result<()> {
    let d = tempdir()?;
    let h = d.path();
    let db = request_index(h)?;
    let src = requests("work");
    let mut cur = src.snapshot(h, Some(0))?;
    db.execute_batch("INSERT INTO threads SELECT 'second',accountID,thread FROM threads WHERE threadID='pending';
      WITH RECURSIVE n(i) AS (SELECT 2 UNION ALL SELECT i+1 FROM n WHERE i<259)
      INSERT INTO mx_room_messages(roomID,eventID) SELECT CASE WHEN i%2=0 THEN 'pending' ELSE 'second' END,'m'||i FROM n;")?;
    for (first, last) in [(1, 128), (129, 256), (257, 259)] {
        assert!(src.check(h, &mut cur, 0, false)?);
        assert_eq!(cur.matches, (first..=last).collect::<Vec<_>>());
        cur = serde_json::from_slice(&serde_json::to_vec(&cur)?)?;
        cur.matches.clear();
    }
    assert!(!src.check(h, &mut cur, 0, false)?);
    db.execute_batch("DELETE FROM mx_room_messages")?;
    assert!(src.check(h, &mut cur, 0, false).is_err());
    Ok(())
}

#[test]
fn mail_requires_folder_and_filters_and_recovers_offline_arrival() -> Result<()> {
    let d = tempdir()?;
    let h = d.path();
    let db = index(h, App::Mail)?;
    db.execute_batch("CREATE TABLE mailboxes(url TEXT);INSERT INTO mailboxes VALUES ('ews://test/Inbox'),('imap://other/INBOX');
 CREATE TABLE addresses(address TEXT);INSERT INTO addresses VALUES ('Peer@example.invalid'),('other@example.invalid');
 CREATE TABLE subjects(subject TEXT);INSERT INTO subjects VALUES ('Re Quotation'),('Other');
 CREATE TABLE messages(mailbox INTEGER,conversation_id INTEGER, sender INTEGER,subject INTEGER, deleted INTEGER,date_received INTEGER,message_id INTEGER,global_message_id INTEGER);
 INSERT INTO messages VALUES (1,77,1,1,0,100,1,1)")?;
    let mut src = Source::Mail {
        mailbox: 1,
        from: Some("peer@example.invalid".into()),
        subject: Some("quOtation".into()),
        conversation: Some(77),
    };
    src.normalize()?;
    let mut cur = src.snapshot(h, None)?;
    db.execute_batch("INSERT INTO messages VALUES (2,77,1,1,0,100,2,2),(1,78,1,1,0,100,3,3),(1,77,2,1,0,100,4,4),(1,77,1,2,0,100,5,5),(1,77,1,1,1,100,6,6),(1,77,1,1,0,1,7,7)")?;
    assert!(!src.check(h, &mut cur, 90, false)?);
    let saved = serde_json::to_string(&cur)?;
    db.execute_batch("INSERT INTO messages VALUES (1,77,1,1,0,110,8,8)")?;
    let mut cur: Cursor = serde_json::from_str(&saved)?;
    assert!(src.check(h, &mut cur, 90, false)?);
    assert_eq!(cur.position, 8);
    db.execute_batch("INSERT INTO messages VALUES (1,77,1,1,0,110,8,9)")?;
    assert!(!src.check(h, &mut cur, 90, false)?);
    db.execute_batch("UPDATE mailboxes SET url='ews://different/Inbox' WHERE rowid=1")?;
    assert!(src.check(h, &mut cur, 90, false).is_err());
    Ok(())
}

#[test]
fn process_events_check_instance_and_do_not_assume_success() -> Result<()> {
    use std::process::Stdio;
    let d = tempdir()?;
    let mut child = Command::new("/usr/bin/false").spawn()?;
    let gone = child.id();
    child.wait()?;
    assert!(
        Source::Process { pid: gone }
            .snapshot(d.path(), None)
            .is_err()
    );
    let mut child = Command::new("/bin/cat").stdin(Stdio::piped()).spawn()?;
    let src = Source::Process { pid: child.id() };
    let mut cur = src.snapshot(d.path(), None)?;
    let mut ev = Events::new()?;
    src.subscribe(d.path(), &cur, &mut ev)?;
    assert!(!src.check(d.path(), &mut cur, 0, false)?);
    let mut other = cur.clone();
    other.position += 1;
    assert!(src.check(d.path(), &mut other, 0, false)?);
    let mut old = cur.clone();
    old.binding = Uuid::new_v4().to_string();
    assert!(src.check(d.path(), &mut old, 0, false)?);
    child.kill()?;
    assert!(ev.wait(Duration::from_secs(3))?);
    assert!(!child.wait()?.success());
    assert!(src.check(d.path(), &mut cur, 0, false)?);
    src.subscribe(d.path(), &cur, &mut Events::new()?)?;
    Ok(())
}

#[test]
fn file_atomic_replace_rearm_and_missing_file() -> Result<()> {
    let d = tempdir()?;
    let path = d.path().join("result");
    let h = d.path();
    let mut src = Source::File { path: path.clone() };
    src.normalize()?;
    let mut cur = src.snapshot(h, None)?;
    for body in ["created", "updated"] {
        let mut ev = Events::new()?;
        src.subscribe(h, &cur, &mut ev)?;
        let mut tmp = tempfile::NamedTempFile::new_in(h)?;
        tmp.write_all(body.as_bytes())?;
        tmp.persist(&path)?;
        assert!(ev.wait(Duration::from_secs(2))?);
        assert!(src.check(h, &mut cur, 0, false)?);
        assert!(!src.check(h, &mut cur, 0, false)?);
    }
    fs::remove_file(&path)?;
    assert!(src.check(h, &mut cur, 0, false)?);
    Ok(())
}
#[test]
fn rejects_broad_filters_and_invalid_identifiers() {
    assert!(
        Source::Mail {
            mailbox: 1,
            from: None,
            subject: Some("order".into()),
            conversation: None
        }
        .normalize()
        .is_err()
    );
    assert!(
        Source::Signal {
            name: "a; command".into()
        }
        .normalize()
        .is_err()
    );
    assert!(uuid("../private").is_err());
    assert!(uuid("--last").is_err());
}

#[test]
fn agy_adapter_checks_id_and_status_and_uses_no_source_text() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempdir()?;
    let home = tmp.path();
    let session = Uuid::new_v4().to_string();
    let dir = home.join(".gemini/antigravity-cli/conversations");
    fs::create_dir_all(&dir)?;
    File::create(dir.join(format!("{session}.db")))?;
    let bin = home.join(".local/bin/agy");
    fs::create_dir_all(bin.parent().unwrap())?;
    let job = Job {
        id: Uuid::new_v4().to_string(),
        session: session.clone(),
        target: Target::Agy,
        codex_idle_only: false,
        agy_model: None,
        hermes: None,
        cwd: home.to_owned(),
        source: Source::Signal {
            name: "internal-reference".into(),
        },
        cursor: Cursor::default(),
        delivery: None,
        stop_after: None,
        since: 0,
        until: None,
        lifetime: None,
        phase: Phase::Dispatching,
        emitted: true,
        generation: 1,
        worker: 0,
        changed: 0,
        attempts: 0,
        retry: 0,
        fault: None,
        reader: None,
        case: None,
        runtime: Default::default(),
    };
    for (id, status, expected) in [
        (&session, "SUCCESS", Phase::Resumed),
        (&session, "FAILED", Phase::Uncertain),
        (&Uuid::new_v4().to_string(), "SUCCESS", Phase::Uncertain),
    ] {
        let answer = serde_json::json!({"conversation_id":id,"status":status,"response":"OK"});
        let script = format!(
            r#"#!/bin/sh
set -eu
[ "$1" = "--conversation" ] && [ "$2" = "{session}" ] && [ "$3" = "--add-dir" ] && [ "$5" = "--print" ] || exit 1
[ "$6" = 'Agent Wake' ] && [ -f "$4/AGENTS.md" ] || exit 2
[ "$7" = "--print-timeout" ] && [ "$9" = "--output-format" ] && [ "${{10}}" = "json" ] || exit 3
f="$4/event.json"
nonce=$(plutil -extract nonce raw "$f")
printf '{{"session":"%s","id":"%s","generation":%s,"nonce":"%s","action":"SEEN"}}\n' "$2" "$(plutil -extract id raw "$f")" "$(plutil -extract generation raw "$f")" "$nonce" > "$4/ack.json"
echo '{answer}'
"#
        );
        fs::write(&bin, script)?;
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;
        assert_eq!(
            dispatch::send(home, &job)?,
            dispatch::Outcome::State(expected)
        );
    }
    let transfer = agy::Transfer::create(home, &job)?;
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(transfer.path().join("event.json"))?)?;
    let token = value["nonce"].as_str().unwrap();
    let line = format!("AW_ACK {} 1 {token} SEEN", job.id);
    for text in [
        "",
        "SUCCESS",
        "BLOCKED",
        &line.replace(token, "bad"),
        &line.replace(" 1 ", " 2 "),
        &line.replace(&job.id, "wrong"),
        &format!("{line}\n{line}"),
    ] {
        let v = serde_json::json!({"conversation_id":session,"status":"SUCCESS","response":text});
        assert_eq!(
            transfer.verify(&job, &v),
            dispatch::Outcome::State(Phase::Uncertain)
        );
    }
    assert!(!transfer.prompt(&job).contains(token));
    let response = serde_json::json!({"conversation_id":session,"status":"SUCCESS","response":"7"});
    let ack = transfer.path().join("ack.json");
    let receipt = serde_json::json!({"id":job.id,"session":session,"nonce":token,"generation":1,"action":"FINISH"});
    let uncertain = dispatch::Outcome::State(Phase::Uncertain);
    for (field, bad) in [
        ("id", serde_json::json!("wrong")),
        ("nonce", serde_json::json!("wrong")),
        ("session", serde_json::json!("wrong")),
        ("generation", serde_json::json!(2)),
        ("action", serde_json::json!("send")),
        ("extra", serde_json::json!(0)),
    ] {
        let mut v = receipt.clone();
        v[field] = bad;
        fs::write(&ack, serde_json::to_vec(&v)?)?;
        assert_eq!(transfer.verify(&job, &response), uncertain);
    }
    fs::write(&ack, serde_json::to_vec(&receipt)?)?;
    assert_eq!(transfer.verify(&job, &response), dispatch::Outcome::Finish);
    // A real headless client may report SUCCESS even when a tool was denied.
    for (field, bad) in [
        ("denied_actions", serde_json::json!([{"name":"read_file"}])),
        ("denied_actions", serde_json::json!(1)),
        ("response", serde_json::json!("   ")),
    ] {
        let mut v = response.clone();
        v[field] = bad;
        assert_eq!(transfer.verify(&job, &v), uncertain);
    }
    let mut blocked = response.clone();
    blocked["response"] = serde_json::json!("BLOCKED");
    assert_eq!(transfer.verify(&job, &blocked), uncertain);
    let backup = transfer.path().join("other");
    fs::rename(&ack, &backup)?;
    std::os::unix::fs::symlink(&backup, &ack)?;
    assert_eq!(transfer.verify(&job, &response), uncertain);
    let mut invalid = job.clone();
    invalid.agy_model = Some("--settings".into());
    assert!(invalid.check_identity().is_err());
    invalid.agy_model = Some("test-model".into());
    assert!(invalid.check_identity().is_ok());
    invalid.target = Target::Codex;
    assert!(invalid.check_identity().is_err());
    Ok(())
}

fn group(args: &[&str]) -> Result<Source> {
    let cmd = Cli::try_parse_from(
        ["agent-wake", "watch", "--target", "wait", "mail-set"]
            .into_iter()
            .chain(args.iter().copied()),
    )?;
    let Action::Watch { mut source, .. } = cmd.command else {
        unreachable!()
    };
    source.normalize()?;
    Ok(source)
}

#[test]
fn mail_set_enforces_account_and_coalesces_copies() -> Result<()> {
    let d = tempdir()?;
    let h = d.path();
    let db = index(h, App::Mail)?;
    db.execute_batch("CREATE TABLE mailboxes(url TEXT);
    INSERT INTO mailboxes VALUES ('ews://test/Inbox'),('ews://test/Junk'),('ews://other/Inbox');
    CREATE TABLE addresses(address TEXT);
    INSERT INTO addresses VALUES ('peer@sub.example.invalid'),('me@example.invalid'),('peer@fakeexample.invalid'),('other@local.invalid'),('second@local.invalid');
    CREATE TABLE subjects(subject TEXT);INSERT INTO subjects VALUES ('Re Ticket-300'),('Other');
    CREATE TABLE messages(mailbox INTEGER,conversation_id INTEGER, sender INTEGER,subject INTEGER, deleted INTEGER,date_received INTEGER,message_id INTEGER,global_message_id INTEGER);")?;
    let src = group(&[
        "--mailboxes",
        "2,1,1",
        "--domain",
        "EXAMPLE.invalid",
        "--exclude-from",
        "me@example.invalid",
        "--conversation",
        "501",
        "--subject",
        "ticket-300",
        "--from",
        "second@local.invalid",
    ])?;
    assert!(
        group(&["--mailboxes", "1,3", "--conversation", "5"])?
            .snapshot(h, None)
            .is_err()
    );
    let mut cur = src.snapshot(h, None)?;
    db.execute_batch("INSERT INTO messages VALUES (3,501,1,1,0,100,1,1),(1,501,2,1,0,100,2,2),(1,5,3,2,0,100,3,3),(1,501,1,1,1,100,4,4)")?;
    assert!(!src.check(h, &mut cur, 90, false)?);
    db.execute_batch("INSERT INTO messages VALUES (2,1,1,2,0,100,5,5),(1,1,1,2,0,100,5,6)")?;
    assert!(src.check(h, &mut cur, 90, false)?);
    assert_eq!(cur.matches, [5]);
    db.execute_batch("INSERT INTO messages VALUES (1,501,4,2,0,100,7,7),(1,1,4,1,0,100,8,8),(2,1,5,2,0,100,9,9),(2,1,1,2,0,100,5,10)")?;
    assert!(src.check(h, &mut cur, 90, false)?);
    assert_eq!(cur.matches, [7, 8, 9]);
    assert_eq!(cur.position, 10);
    db.execute_batch("INSERT INTO messages VALUES (1,1,1,2,0,100,7,11)")?;
    assert!(!src.check(h, &mut cur, 90, false)?);
    db.execute_batch("UPDATE mailboxes SET url='ews://other/Archive' WHERE rowid=2")?;
    assert!(src.check(h, &mut cur, 90, false).is_err());
    Ok(())
}
#[test]
fn rejects_empty_or_excessive_mail_set_selectors() {
    for flags in [
        vec!["--mailboxes", "1"],
        vec!["--mailboxes", "1", "--domain", "%.invalid"],
        vec!["--mailboxes", "1", "--subject", "re"],
        vec!["--mailboxes", "1", "--from", "foo@@host"],
        vec!["--mailboxes", "1", "--conversation", "0"],
        vec![
            "--mailboxes",
            "1",
            "--conversation",
            "1",
            "--reconcile-seconds",
            "1",
        ],
    ] {
        assert!(group(&flags).is_err());
    }
}
#[test]
fn paging_does_not_skip_unread_rows() {
    let mut cur = Cursor::default();
    let rows = |start, end| (start..=end).map(|id: i64| (id, id.to_string())).collect();
    assert!(cur.observe(129, rows(1, 129)));
    assert_eq!((cur.position, cur.matches.len()), (128, 128));
    assert!(cur.observe(129, rows(129, 129)));
    assert_eq!(cur.matches, [129]);
    assert_eq!(cur.recent.len(), 128);
}
#[test]
fn legacy_cursor_remembers_last_match() -> Result<()> {
    let mut cur = Cursor::default();
    assert!(cur.observe(1, vec![(1, "abc".into())]));
    let mut val = serde_json::to_value(&cur)?;
    for key in ["matches", "recent"] {
        val.as_object_mut().unwrap().remove(key);
    }
    let mut legacy: Cursor = serde_json::from_value(val)?;
    assert!(!legacy.observe(2, vec![(2, "abc".into())]));
    Ok(())
}
#[test]
fn store_isolates_corrupt_entries_without_following_symlinks() -> Result<()> {
    let tmp = tempdir()?;
    let s = Store::new(tmp.path().to_owned())?;
    let other = s.root.join("keep");
    fs::write(&other, "preserve")?;
    std::os::unix::fs::symlink(&other, s.folder(true).join("link"))?;
    fs::write(s.folder(true).join("broken"), "{")?;
    s.repair()?;
    assert_eq!(fs::read_to_string(other)?, "preserve");
    assert_eq!(fs::read_dir(s.root.join("quarantine"))?.count(), 2);
    assert!(s.jobs(true)?.is_empty());
    Ok(())
}

#[test]
fn store_refuses_unsafe_parents_and_shared_locks() -> Result<()> {
    let tmp = tempdir()?;
    let home = tmp.path().canonicalize()?;
    let outside = tempdir()?;
    let library = home.join("Library");
    std::os::unix::fs::symlink(outside.path(), &library)?;
    assert!(Store::new(home.clone()).is_err());
    assert_eq!(fs::read_dir(outside.path())?.count(), 0);
    fs::remove_file(&library)?;
    fs::create_dir(&library)?;
    fs::set_permissions(&library, fs::Permissions::from_mode(0o777))?;
    assert!(Store::new(home.clone()).is_err());
    assert_eq!(fs::read_dir(&library)?.count(), 0);
    fs::set_permissions(&library, fs::Permissions::from_mode(0o700))?;
    let s = Store::new(home)?;
    let keep = outside.path().join("keep");
    fs::write(&keep, "original")?;
    let lock = s.root.join("state.lock");
    fs::hard_link(&keep, &lock)?;
    assert!(s.lock("state.lock").is_err());
    fs::remove_file(&lock)?;
    std::os::unix::fs::symlink(&keep, &lock)?;
    assert!(s.lock("state.lock").is_err());
    fs::remove_file(lock)?;
    assert_eq!(fs::read_to_string(keep)?, "original");
    drop(s.lock("state.lock")?);
    Ok(())
}

#[test]
fn databases_are_local_regular_and_read_only() -> Result<()> {
    let tmp = tempdir()?;
    let db = tmp.path().join("db");
    let alias = tmp.path().join("alias");
    rusqlite::Connection::open(&db)?.execute_batch("CREATE TABLE protected (v);")?;
    assert!(
        sources::read_db(&db)?
            .execute_batch("DROP TABLE protected;")
            .is_err()
    );
    std::os::unix::fs::symlink(&db, &alias)?;
    assert!(sources::read_db(&alias).is_err());
    fs::remove_file(&alias)?;
    fs::hard_link(&db, &alias)?;
    assert!(sources::read_db(&db).is_err());
    fs::remove_file(&alias)?;
    fs::set_permissions(&db, fs::Permissions::from_mode(0o666))?;
    assert!(sources::read_db(&db).is_err());
    Ok(())
}

#[test]
fn duplicate_registration_rejects_replaced_bindings_but_keeps_progress() -> Result<()> {
    use agent_wake::{alerts::Alert, arrival::Arrival, web_badge::WindowBadge};
    let dir = tempdir()?;
    let inbox = dir.path().canonicalize()?.join("drop");
    fs::create_dir(&inbox)?;
    let mut old = local_signal(dir.path(), "");
    old.source = Source::Arrival(Arrival {
        directory: inbox.clone(),
        extension: "csv".into(),
        prefix: None,
        bytes: None,
        quiet_ms: 100,
    });
    old.cursor = old.source.snapshot(dir.path(), None)?;
    let mut request = old.clone();
    fs::write(inbox.join("orders.csv"), b"new")?;
    request.cursor = request.source.snapshot(dir.path(), None)?;
    assert_ne!(old.cursor.recent, request.cursor.recent);
    assert!(old.same_instance(&request));
    fs::rename(&inbox, dir.path().join("moved"))?;
    fs::create_dir(&inbox)?;
    request.cursor = request.source.snapshot(dir.path(), None)?;
    assert!(old.overlaps(&request) && !old.same_instance(&request));

    old.source = Source::AppAlert(Alert {
        app: "org.example.app".into(),
        instagram: false,
    });
    old.cursor.binding = "0".into();
    old.cursor.stamp = "original".into();
    request = old.clone();
    request.cursor.binding = "3".into();
    request.cursor.position = 100;
    assert!(old.same_instance(&request));
    old.cursor.binding = "2".into();
    assert!(!old.same_instance(&request));
    old.cursor.binding = "3".into();
    request.cursor.stamp = "replacement".into();
    assert!(!old.same_instance(&request));

    old.source = Source::WindowBadge(WindowBadge {
        pid: 42,
        label: "a".repeat(64),
    });
    request = old.clone();
    request.cursor.badge = Some(agent_wake::web_badge::Reading::initial(7));
    assert!(old.same_instance(&request));
    request.cursor.stamp = "new-window".into();
    assert!(!old.same_instance(&request));
    request.cursor = old.cursor.clone();
    request.cursor.position += 1;
    assert!(!old.same_instance(&request));
    request.cursor = old.cursor.clone();
    request.cursor.binding = "another-boot".into();
    assert!(!old.same_instance(&request));
    Ok(())
}

pub(super) fn local_signal(home: &Path, name: &str) -> Job {
    Job {
        id: Uuid::new_v4().to_string(),
        session: String::new(),
        target: Target::Wait,
        codex_idle_only: false,
        agy_model: None,
        hermes: None,
        cwd: home.to_owned(),
        source: Source::Signal { name: name.into() },
        cursor: Cursor::default(),
        delivery: None,
        stop_after: None,
        since: 0,
        until: None,
        lifetime: None,
        phase: Phase::Armed,
        emitted: false,
        generation: 1,
        worker: 0,
        changed: now(),
        attempts: 0,
        retry: 0,
        fault: None,
        reader: None,
        case: None,
        runtime: Default::default(),
    }
}

#[test]
fn counter_backoff_is_bounded_and_extends_only_for_slow_reads() {
    let slow = Duration::from_millis(350);
    let fast = slow - Duration::from_millis(1);
    for (i, delay) in [2, 6, 20, 60].into_iter().enumerate() {
        assert_eq!(observer::counter_backoff(i, fast), Some(delay));
        assert_eq!(observer::counter_backoff(i, slow), Some(delay));
    }
    assert_eq!(observer::counter_backoff(4, fast), None);
    assert_eq!(observer::counter_backoff(4, slow), Some(90));
    assert_eq!(observer::counter_backoff(5, slow), Some(180));
    assert_eq!(observer::counter_backoff(5, fast), None);
    assert_eq!(observer::counter_backoff(6, slow), None);
    assert_eq!(observer::counter_backoff(usize::MAX, slow), None);
}

pub(super) fn inbox_counter(home: &Path) -> Result<Job> {
    use agent_wake::web_badge::{Control, Reading, WebBadge};
    let mut job = local_signal(home, "inbox");
    let mut rule = WebBadge {
        pid: 42,
        origin: "https://example.org".into(),
        path: "/inbox".into(),
        label: "Unread".into(),
        role: Control::Toggle,
        title_label: None,
        title_idle_seconds: None,
        zero_on_bare_link: false,
        unique_window: true,
        login_origin: None,
    };
    rule.normalize()?;
    job.source = Source::WebBadge(Box::new(rule));
    job.cursor.badge = Some(Reading::initial(3));
    Ok(job)
}

#[test]
fn reviewed_web_count_preserves_an_arrival_during_rearm() -> Result<()> {
    let dir = tempdir()?;
    let mut job = inbox_counter(dir.path())?;
    let badge = job.cursor.badge.as_mut().unwrap();
    assert!(badge.observe(Some(4)));
    let saved = job.clone();
    assert!(job.apply_reviewed_count(5).is_err());
    assert_eq!(job, saved);
    job.apply_reviewed_count(4)?;
    assert_eq!(job, saved);

    // One read, then one arrival before the new reader's first sample.
    job.apply_reviewed_count(3)?;
    let badge = job.cursor.badge.as_mut().unwrap();
    assert!(!badge.observe(None));
    assert!(badge.observe(Some(4)));
    assert_eq!(badge.previous, Some(3));
    assert!(!badge.observe(Some(4)));

    job.apply_reviewed_count(0)?;
    let badge = job.cursor.badge.as_mut().unwrap();
    assert!(!badge.observe(Some(0)));
    assert!(badge.observe(Some(1)));
    assert_eq!(badge.previous, Some(0));
    job.cursor.badge = None;
    assert!(job.apply_reviewed_count(0).is_err());
    let mut other = local_signal(dir.path(), "local");
    assert!(other.apply_reviewed_count(0).is_err());
    Ok(())
}

#[test]
fn reviewed_count_requires_a_generation_and_excludes_message_batches() {
    let args = ["agent-wake", "rearm", "id", "--reviewed-count", "0"];
    assert!(Cli::try_parse_from(args).is_err());
    let with_gen = [&args[..], &["--generation", "2"]].concat();
    assert!(Cli::try_parse_from(&with_gen).is_ok());
    assert!(Cli::try_parse_from(with_gen.into_iter().chain(["--per-message"])).is_err());
}

#[test]
fn long_counter_reconnect_reports_its_generation_without_consuming_it() -> Result<()> {
    let dir = tempdir()?;
    let store = Store::new(dir.path().to_owned())?;
    let mut job = inbox_counter(&store.home)?;
    job.phase = Phase::Retrying;
    job.retry = now() + 180;
    job.attempts = 6;
    job.generation = 3;
    job.cursor.badge.as_mut().unwrap().observe(None);
    store.save(&job)?;
    assert_eq!(store.wait(&job.id, 1, true, Some(3))?, job);
    assert!(store.wait(&job.id, 0, false, Some(3)).is_err());
    assert!(store.wait(&job.id, 0, true, Some(2)).is_err());
    assert!(store.verify_arm(&job.id).is_err());
    assert_eq!(receipt(&job)["counter_available"], false);
    assert_eq!(store.get(&job.id)?, job);
    Ok(())
}

#[test]
fn listener_restart_preserves_blocked_readers_and_owns_their_deadlines() -> Result<()> {
    let d = tempdir()?;
    let store = Store::new(d.path().to_owned())?;
    let _guard = store.lock("state.lock")?;
    let mut blocked = local_signal(&store.home, "blocked");
    blocked.phase = Phase::NeedsHost;
    blocked.runtime.boot = recovery::boot()?.to_owned();
    blocked.worker = 0;
    blocked.fault = Some("reader unavailable".into());
    blocked.changed = now() - 3600;
    blocked.until = Some(now() + 3600);
    blocked.generation = 3;
    blocked.cursor.position = 37;
    store.save(&blocked)?;
    let armed = local_signal(&store.home, "active");
    store.save(&armed)?;
    recovery::note_start(&store)?;
    blocked.worker = std::process::id();
    assert_eq!(store.get(&blocked.id)?, blocked);
    assert_eq!(store.get(&armed.id)?, armed);
    Ok(())
}

#[test]
fn per_message_replays_a_burst_across_restarts_without_rewinding() -> Result<()> {
    use sha2::{Digest, Sha256};
    let d = tempdir()?;
    let s = Store::new(d.path().to_owned())?;
    let db = index(&s.home, App::Beeper)?;
    db.execute_batch(
        "CREATE TABLE threads(threadID TEXT,accountID TEXT);
        INSERT INTO threads VALUES('room','account');
        CREATE TABLE mx_room_messages(id INTEGER PRIMARY KEY,roomID TEXT DEFAULT 'room',
          eventID TEXT,senderContactID TEXT DEFAULT 'peer',isSentByMe INTEGER DEFAULT 0,
          isDeleted INTEGER DEFAULT 0,isDetached INTEGER DEFAULT 0,timestamp INTEGER DEFAULT 2000,
          type TEXT DEFAULT 'TEXT');",
    )?;
    let mut job = local_signal(&s.home, "batch");
    job.source = Source::Beeper {
        account: "account".into(),
        chat: "room".into(),
        sender: Some("peer".into()),
    };
    job.cursor = job.source.snapshot(&s.home, None)?;
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<266)
        INSERT INTO mx_room_messages(eventID) SELECT 'message-' || ((i+1)/2) FROM n;",
    )?;
    job.phase = Phase::Matched;
    assert!(job.source.check(&s.home, &mut job.cursor, 0, false)?);
    assert_eq!(job.cursor.matches.len(), 64);
    // The first result was a batch. Convert it after the first row was handled.
    job.split_batch()?;
    s.save(&job)?;
    for generation in 1..=133 {
        let fresh = Store::new(d.path().to_owned())?;
        fresh.repair()?;
        let mut j = fresh.get(&job.id)?;
        assert_eq!(j.generation, generation);
        assert_eq!(j.phase, Phase::Matched);
        assert_eq!(j.cursor.matches, [i64::from(generation * 2 - 1)]);
        assert_eq!(j.cursor.recent.last(), j.cursor.last.as_ref());
        assert_eq!(
            j.cursor.last.as_deref(),
            Some(hex::encode(Sha256::digest(format!("message-{generation}"))).as_str())
        );
        j.split_batch()?;
        let position = j.cursor.position;
        fresh.rearm(&mut j)?;
        assert_eq!(j.cursor.position, position);
        if j.phase == Phase::Starting {
            assert!(!j.emitted);
            assert!(j.cursor.matches.is_empty());
            assert_eq!(
                j.source.check(&s.home, &mut j.cursor, 0, false)?,
                generation != 133
            );
            if generation < 133 {
                j.split_batch()?;
                j.phase = Phase::Matched;
                fresh.save(&j)?;
            } else {
                assert_eq!(j.cursor.position, 266);
                assert_eq!(j.cursor.recent.len(), 128);
            }
        } else {
            assert!(j.emitted);
            assert_eq!(j.phase, Phase::Matched);
        }
    }
    Ok(())
}

#[test]
fn bounded_burst_survives_reload_and_discards_only_excess_messages() -> Result<()> {
    let d = tempdir()?;
    let s = Store::new(d.path().to_owned())?;
    let mut j = local_signal(&s.home, "test");
    j.source = Source::Beeper {
        account: "account".into(),
        chat: "room".into(),
        sender: None,
    };
    j.phase = Phase::Matched;
    j.stop_after = Some(3);
    assert!(j.check_identity().is_err());
    assert!(j.cursor.observe(
        7,
        vec![
            (1, "a".into()),
            (2, "a".into()),
            (3, "b".into()),
            (4, "c".into()),
            (5, "d".into()),
            (6, "e".into()),
            (7, "f".into())
        ]
    ));
    j.split_batch()?;
    s.save(&j)?;
    let other = local_signal(&s.home, "other");
    s.save(&other)?;
    for (generation, row) in [(1, 1), (2, 3), (3, 4)] {
        let fresh = Store::new(s.home.clone())?;
        let _lock = fresh.lock("state.lock")?;
        fresh.repair()?;
        let mut current = fresh.get(&j.id)?;
        assert_eq!(current.generation, generation);
        assert_eq!(current.stop_after, Some(3));
        assert_eq!(current.cursor.matches, [row]);
        let data = serde_json::to_value(&current)?;
        assert_eq!(
            data["delivery"]["pending"].as_array().unwrap().len(),
            (3 - generation) as usize
        );
        assert_eq!(receipt(&current)["last_generation"], generation == 3);
        let result = fresh.rearm(&mut current)?;
        assert_eq!(matches!(result, store::Rearm::Finished), generation == 3);
    }
    s.repair()?;
    assert!(s.get(&j.id).is_err());
    assert!(!s.path(&j.id, true).exists() && !s.path(&j.id, false).exists());
    assert_eq!(s.get(&other.id)?, other);
    Ok(())
}

#[test]
fn pending_failed_and_uncertain_are_never_counted_as_delivery() -> Result<()> {
    let d = tempdir()?;
    let s = Store::new(d.path().to_owned())?;
    let mut j = local_signal(&s.home, "no-event");
    j.stop_after = Some(1);
    for phase in [
        Phase::Starting,
        Phase::Armed,
        Phase::Retrying,
        Phase::NeedsHost,
        Phase::Expired,
        Phase::Uncertain,
        Phase::Failed,
    ] {
        j.phase = phase;
        s.save(&j)?;
        let mut attempt = s.get(&j.id)?;
        assert!(s.rearm(&mut attempt).is_err());
        assert_eq!(s.get(&j.id)?, j);
    }
    Ok(())
}

#[test]
fn per_message_requires_a_stable_batch_and_an_indexed_source() -> Result<()> {
    let mut j = local_signal(Path::new("/"), "outcome");
    assert!(j.split_batch().is_err());
    j.delivery = Some(Default::default());
    assert!(j.check_identity().is_err());
    j.source = Source::Mail {
        mailbox: 1,
        from: Some("sender@example.org".into()),
        conversation: None,
        subject: None,
    };
    assert!(j.split_batch().is_err());
    assert!(j.cursor.observe(
        40,
        vec![(3, "a".into()), (19, "b".into()), (25, "c".into())]
    ));
    let mut bad = j.clone();
    bad.cursor.recent.clear();
    assert!(bad.split_batch().is_err());
    j.split_batch()?;
    assert_eq!(j.cursor.matches, [3]);
    j.cursor.matches.clear();
    assert!(j.delivery.as_mut().unwrap().next_message(&mut j.cursor));
    assert_eq!(j.cursor.matches, [19]);
    assert_eq!(j.cursor.position, 40);
    assert!(j.check_identity().is_ok());
    Ok(())
}

#[test]
fn publish_survives_partial_cleanup_and_skips_concurrent_cancellation() -> Result<()> {
    let d = tempdir()?;
    let s = Store::new(d.path().to_owned())?;
    let a = local_signal(&s.home, "a");
    let b = local_signal(&s.home, "b");
    let c = local_signal(&s.home, "c");
    s.publish(&[&a, &b, &c])?;
    let result = |job: &Job| {
        let mut next = job.clone();
        next.phase = Phase::Matched;
        (job.clone(), next)
    };
    let batch = [result(&a), result(&b), result(&c)];
    let before = s.path(&a.id, true);
    let prior = s.root.join("prior");
    fs::copy(&before, &prior)?;
    fs::remove_file(s.path(&b.id, true))?;
    s.commit_matches(&batch)?;
    assert!(s.get(&b.id).is_err());
    assert_eq!(s.get(&c.id)?.phase, Phase::Matched);
    // Simulate process death before deleting an obsolete pending entry.
    fs::rename(&prior, &before)?;
    assert_eq!(s.get(&a.id)?.phase, Phase::Matched);
    s.repair()?;
    assert!(!before.exists());
    // The opposite crash window occurs while rearming. The higher
    // generation must win, including before startup reconciliation.
    let obsolete = s.path(&a.id, false);
    fs::copy(&obsolete, &prior)?;
    let mut next = a.clone();
    next.generation += 1;
    s.save(&next)?;
    fs::rename(&prior, &obsolete)?;
    assert_eq!(s.get(&a.id)?, next);
    s.repair()?;
    assert!(!obsolete.exists());
    assert_eq!(s.get(&a.id)?, next);
    Ok(())
}

#[test]
fn exact_watch_ignores_neighbors_and_triggers_on_each_transition() -> Result<()> {
    let d = tempdir()?;
    let s = Store::new(d.path().to_owned())?;
    let mut one = local_signal(&s.home, "one");
    let mut other = local_signal(&s.home, "two");
    s.save(&one)?;
    for next in [
        Phase::Armed,
        Phase::Matched,
        Phase::Starting,
        Phase::Armed,
        Phase::Expired,
    ] {
        let mut events = Events::new()?;
        assert_eq!(s.observed(&one.id, &mut events)?, one);
        for _ in 0..4 {
            other.generation += 1;
            s.save(&other)?;
        }
        assert!(!events.wait(Duration::ZERO)?);
        one.phase = next;
        if next == Phase::Starting {
            one.generation += 1;
        }
        s.save(&one)?;
        assert!(events.wait(Duration::from_secs(2))?);
    }
    let mut events = Events::new()?;
    s.observed(&one.id, &mut events)?;
    fs::remove_file(s.path(&one.id, false))?;
    assert!(events.wait(Duration::from_secs(2))?);
    assert!(s.observed(&one.id, &mut Events::new()?).is_err());
    Ok(())
}

#[test]
fn rearm_rechecks_cross_session_cycles_before_changing_generation() -> Result<()> {
    use agent_wake::turn::{Harness, Turn};
    let d = tempdir()?;
    let s = Store::new(d.path().to_owned())?;
    let a = Uuid::new_v4().to_string();
    let b = Uuid::new_v4().to_string();
    let c = Uuid::new_v4().to_string();
    let edge = |from: &str, to: &str| {
        let mut j = local_signal(&s.home, "");
        j.source = Source::Turn(Turn {
            harness: Harness::Codex,
            from_session: from.into(),
            from_profile: None,
            transcript: None,
        });
        j.target = Target::Codex;
        j.session = to.into();
        j
    };
    s.save(&edge(&b, &c))?;
    s.save(&edge(&c, &a))?;
    let mut old = edge(&a, &b);
    old.phase = Phase::Resumed;
    s.save(&old)?;
    assert!(s.rearm(&mut old).is_err());
    assert_eq!(s.get(&old.id)?.generation, 1);
    assert_eq!(s.get(&old.id)?.phase, Phase::Resumed);
    Ok(())
}

#[test]
fn agy_target_points_app_conversations_to_agy_app() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let d = tempdir()?;
    let home = d.path();
    let session = Uuid::new_v4().to_string();
    let agy_bin = home.join(".local/bin/agy");
    fs::create_dir_all(agy_bin.parent().unwrap())?;
    fs::write(&agy_bin, "#!/bin/sh\nexit 0\n")?;
    fs::set_permissions(&agy_bin, fs::Permissions::from_mode(0o700))?;
    let app_conv = home.join(".gemini/antigravity/conversations");
    fs::create_dir_all(&app_conv)?;
    fs::write(app_conv.join(format!("{session}.db")), b"")?;

    let mut j = local_signal(home, "probe");
    j.target = Target::Agy;
    j.session = session;
    let err = dispatch::validate(home, &j).unwrap_err().to_string();
    assert!(err.contains("--target agy-app"), "unexpected error: {err}");
    Ok(())
}

#[test]
fn agy_app_check_chain_rejects_self_cycle() -> Result<()> {
    use agent_wake::turn::{Harness, Turn};
    let d = tempdir()?;
    let s = Store::new(d.path().to_owned())?;
    let a = Uuid::new_v4().to_string();
    let mut j = local_signal(&s.home, "");
    j.source = Source::Turn(Turn {
        harness: Harness::AgyApp,
        from_session: a.clone(),
        from_profile: None,
        transcript: None,
    });
    j.target = Target::AgyApp;
    j.session = a;
    assert!(j.check_chain(&[]).is_err());
    Ok(())
}

#[test]
fn beeper_poll_responses_wake_filter_edit_and_deduplicate() -> Result<()> {
    let d = tempdir()?;
    let home = d.path();
    let db = index(home, App::Beeper)?;
    db.execute_batch(
        r#"CREATE TABLE threads(threadID TEXT, accountID TEXT);
           INSERT INTO threads VALUES('room','account'),('elsewhere','other');
           CREATE TABLE mx_room_messages(id INTEGER PRIMARY KEY, roomID TEXT, eventID TEXT, senderContactID TEXT,
             isSentByMe INTEGER DEFAULT 0, isDeleted INTEGER DEFAULT 0, isDetached INTEGER DEFAULT 0,
             timestamp INTEGER DEFAULT 100000, type TEXT DEFAULT 'TEXT');
           INSERT INTO mx_room_messages(roomID, eventID, senderContactID) VALUES('room', 'old-msg', 'peer');
           CREATE TABLE mx_poll_responses(roomID TEXT, responseID TEXT, pollEventID TEXT, senderID TEXT,
             answerIDs JSON, "order" INTEGER, timestamp INTEGER, isEdited INTEGER DEFAULT 0,
             isDeleted INTEGER DEFAULT 0, isSentByMe INTEGER DEFAULT 0);
           INSERT INTO mx_poll_responses(roomID, responseID, pollEventID, senderID, answerIDs, "order", timestamp)
             VALUES('room', 'resp-0', 'poll-1', 'peer', '["a"]', 10, 100000);"#,
    )?;
    let src = Source::Beeper {
        account: "account".into(),
        chat: "1".into(),
        sender: Some("peer".into()),
    };
    let mut cur = src.snapshot(home, None)?;
    assert_eq!(cur.poll_position, Some(10));
    assert!(!src.check(home, &mut cur, 90, false)?);

    // Filtered votes (own, deleted, old timestamp, other room, other sender) must NOT wake.
    let mut ev = Events::new()?;
    src.subscribe(home, &cur, &mut ev)?;
    db.execute_batch(
        r#"INSERT INTO mx_poll_responses(roomID, responseID, pollEventID, senderID, answerIDs, "order", timestamp, isSentByMe, isDeleted) VALUES
           ('room', 'own-v', 'poll-1', 'peer', '["a"]', 11, 100000, 1, 0),
           ('room', 'del-v', 'poll-1', 'peer', '["a"]', 12, 100000, 0, 1),
           ('room', 'old-v', 'poll-1', 'peer', '["a"]', 13, 1000, 0, 0),
           ('elsewhere', 'other-room-v', 'poll-1', 'peer', '["a"]', 14, 100000, 0, 0),
           ('room', 'other-sender-v', 'poll-1', 'other', '["a"]', 15, 100000, 0, 0);"#,
    )?;
    assert!(ev.wait(Duration::from_secs(2))?);
    assert!(!src.check(home, &mut cur, 90, false)?);
    assert_eq!(cur.poll_position, Some(15));
    assert!(cur.poll_matches.is_empty());

    // Real vote wakes even with zero new rows in mx_room_messages.
    db.execute_batch(
        r#"INSERT INTO mx_poll_responses(roomID, responseID, pollEventID, senderID, answerIDs, "order", timestamp)
           VALUES('room', 'resp-1', 'poll-1', 'peer', '["b"]', 20, 100000);"#,
    )?;
    assert!(src.check(home, &mut cur, 90, false)?);
    assert_eq!(cur.poll_position, Some(20));
    assert_eq!(cur.poll_matches.len(), 1);
    assert!(!src.check(home, &mut cur, 90, false)?);

    // Edited vote (same responseID, higher order) wakes again.
    db.execute_batch(
        r#"INSERT INTO mx_poll_responses(roomID, responseID, pollEventID, senderID, answerIDs, "order", timestamp, isEdited)
           VALUES('room', 'resp-1', 'poll-1', 'peer', '["c"]', 25, 100000, 1);"#,
    )?;
    assert!(src.check(home, &mut cur, 90, false)?);
    assert_eq!(cur.poll_position, Some(25));

    // Legacy index without mx_poll_responses still works cleanly.
    let d2 = tempdir()?;
    let home2 = d2.path();
    let db2 = index(home2, App::Beeper)?;
    db2.execute_batch(
        "CREATE TABLE threads(threadID TEXT, accountID TEXT);
         INSERT INTO threads VALUES('room','account');
         CREATE TABLE mx_room_messages(id INTEGER PRIMARY KEY, roomID TEXT, eventID TEXT, senderContactID TEXT,
           isSentByMe INTEGER DEFAULT 0, isDeleted INTEGER DEFAULT 0, isDetached INTEGER DEFAULT 0,
           timestamp INTEGER DEFAULT 100000, type TEXT DEFAULT 'TEXT');",
    )?;
    let mut cur2 = src.snapshot(home2, None)?;
    assert_eq!(cur2.poll_position, None);
    assert!(!src.check(home2, &mut cur2, 90, false)?);
    Ok(())
}
