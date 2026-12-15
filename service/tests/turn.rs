use agent_wake::{
    events::Events,
    sources::Source,
    turn::{Ending, Harness, Turn},
};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde_json::json;
use std::{fs, io::Write, time::Duration};
use uuid::Uuid;

#[test]
fn grok_only_reports_new_terminal_events_for_the_selected_log() -> Result<()> {
    let d = tempfile::tempdir()?;
    let home = d.path().canonicalize()?;
    let id = Uuid::new_v4().to_string();
    let session = home.join(".grok/sessions/%2Fproject").join(&id);
    fs::create_dir_all(&session)?;
    let path = session.join("events.jsonl");
    let mut log = fs::File::create_new(&path)?;
    let event = |kind: &str, outcome: &str, second: u8| {
        json!({
            "type": kind, "outcome":outcome,
            "ts":format!("2001-01-01T00:00:{second:02}.123Z"),"other":"discard-me"
        })
    };
    writeln!(log, "{}", event("turn_ended", "completed", 0))?;
    let mut source = Turn {
        harness: Harness::Grok,
        from_session: id.clone(),
        from_profile: None,
        transcript: Some(path.clone()),
    };
    source.normalize()?;
    let mut cur = source.snapshot(&home)?;
    let mut events = Events::new()?;
    source.subscribe(&home, &cur, &mut events)?;
    writeln!(log, "{}", event("tool_completed", "completed", 1))?;
    writeln!(log, "{}", event("turn_ended", "pending", 2))?;
    write!(log, "{}", event("turn_ended", "completed", 3))?;
    ensure!(events.wait(Duration::from_secs(2))?);
    assert!(!source.check(&home, &mut cur)?);
    writeln!(log)?;
    writeln!(log, "{}", event("turn_ended", "completed", 3))?;
    writeln!(log, "{}", event("turn_ended", "failed", 4))?;
    assert!(source.check(&home, &mut cur)?);
    assert_eq!(cur.ending, Some(Ending::Completed));
    assert!(source.check(&home, &mut cur)?);
    assert_eq!(cur.ending, Some(Ending::Failed));
    assert!(!source.check(&home, &mut cur)?);
    assert!(!serde_json::to_string(&cur)?.contains("discard-me"));
    source.from_session = Uuid::new_v4().to_string();
    assert!(source.snapshot(&home).is_err());
    source.from_session = id;
    source.transcript = Some(session.join("chat_history.jsonl"));
    fs::copy(&path, source.transcript.as_ref().unwrap())?;
    assert!(source.snapshot(&home).is_err());
    source.transcript = Some(path.clone());
    fs::rename(&path, session.join("prior"))?;
    fs::write(&path, "")?;
    assert!(source.check(&home, &mut cur).is_err());
    Ok(())
}

#[test]
fn opencode_observes_completed_messages_and_idle_not_tools_or_other_sessions() -> Result<()> {
    for v in [1, 2] {
        let d = tempfile::tempdir()?;
        let home = d.path().canonicalize()?;
        let dir = home.join(".local/share/opencode");
        fs::create_dir_all(&dir)?;
        let path = dir.join("opencode.db");
        let db = Connection::open(&path)?;
        let table = if v == 1 { "session" } else { "session_v2" };
        db.execute_batch(&format!("PRAGMA journal_mode=WAL;
          CREATE TABLE {table}(id TEXT PRIMARY KEY, time_created INT, time_archived INT, version TEXT);
          CREATE TABLE event(aggregate_id TEXT, seq INT, type TEXT, data TEXT);
          CREATE TABLE session_message(session_id TEXT,id TEXT,seq INT,type TEXT,data TEXT);"))?;
        let sid = format!("ses_{}", "a".repeat(26));
        let foreign = format!("ses_{}", "b".repeat(26));
        db.execute(
            &format!("INSERT INTO {table} VALUES(?1,10,NULL,'{v}.1.0')"),
            [&sid],
        )?;
        let add = |session: &str, seq: i64, n: i64, why: &str, done: bool| -> Result<()> {
            let msg = format!("msg_{n:026}");
            if v == 1 {
                let mut data = json!({"sessionID":session,"info":{"role":"assistant","sessionID":session,
                    "id":msg, "time":{"created":1},"finish":why, "modelID":"discard-me"}});
                if done {
                    data["info"]["time"]["completed"] = json!(2)
                }
                if why == "error" {
                    data["info"].as_object_mut().unwrap().remove("finish");
                    data["info"]["error"] =
                        json!({"name":"APIError","data":{"message":"discard-me"}});
                }
                db.execute(
                    "INSERT INTO event VALUES(?1,?2,'message.updated.1',?3)",
                    rusqlite::params![session, seq, data.to_string()],
                )?;
            } else {
                let data = json!({"time":{"created":2},"outcome":why,"content":"discard-me"});
                let kind = if done { "idle" } else { "assistant" };
                db.execute(
                    "INSERT INTO session_message VALUES(?1,?2,?3,?4,?5)",
                    rusqlite::params![session, msg, seq, kind, data.to_string()],
                )?;
            }
            Ok(())
        };
        let success = if v == 1 { "stop" } else { "succeeded" };
        add(&sid, 0, 1, success, true)?;
        let turn = Turn {
            harness: Harness::Opencode,
            from_session: sid.clone(),
            from_profile: None,
            transcript: None,
        };
        let source = Source::Turn(turn.clone());
        assert!(source.sqlite());
        let mut cur = source.snapshot(&home, None)?;
        let mut events = Events::new()?;
        source.subscribe(&home, &cur, &mut events)?;
        if v == 1 {
            add(&sid, 1, 1, success, true)?;
        }
        add(&foreign, 22, 2, success, true)?;
        add(&sid, 2, 3, "tool-calls", v == 1)?;
        add(&sid, 3, 4, success, false)?;
        ensure!(events.wait(Duration::from_secs(2))?);
        assert!(!source.check(&home, &mut cur, 0, false)?);
        db.execute_batch("BEGIN IMMEDIATE")?;
        add(&sid, 4, 4, success, true)?;
        assert!(!source.check(&home, &mut cur, 0, false)?);
        db.execute_batch("COMMIT")?;
        // One ID can appear in more than one event on the same stream.
        add(&sid, 5, 4, success, true)?;
        add(&sid, 6, 5, if v == 1 { "error" } else { "failed" }, true)?;
        assert!(source.check(&home, &mut cur, 0, false)?);
        assert_eq!(cur.ending, Some(Ending::Completed));
        assert!(source.check(&home, &mut cur, 0, false)?);
        assert_eq!(cur.ending, Some(Ending::Failed));
        assert!(!source.check(&home, &mut cur, 0, false)?);
        assert!(!serde_json::to_string(&cur)?.contains("discard-me"));
        let mut bad = turn.clone();
        bad.from_session = "ses_../../missing".to_owned();
        assert!(bad.snapshot(&home).is_err());
        bad.from_session = foreign;
        assert!(bad.snapshot(&home).is_err());
        db.execute_batch(&format!("UPDATE {table} SET time_created=11"))?;
        assert!(source.check(&home, &mut cur, 0, false).is_err());
        db.execute_batch(&format!("UPDATE {table} SET time_archived=12"))?;
        assert!(turn.snapshot(&home).is_err());
    }
    Ok(())
}

#[test]
fn codex_endings_preserve_gaps_and_ignore_copies() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let sid = Uuid::new_v4().to_string();
    let root = h.join(".codex/sessions/2000/01/01");
    fs::create_dir_all(&root)?;
    let path = root.join(format!("rollout-2000-01-01T00-00-00-{sid}.jsonl"));
    let db = Connection::open(h.join(".codex/state_5.sqlite"))?;
    db.execute_batch("CREATE TABLE threads(id TEXT,rollout_path TEXT,archived INTEGER)")?;
    db.execute(
        "INSERT INTO threads VALUES(?1,?2,0)",
        [&sid, path.to_str().unwrap()],
    )?;
    let record = |kind: &str| json!({"type":"event_msg","payload":{"type":kind,"turn_id":Uuid::new_v4().to_string(),"last_agent_message":"discard-me"}});
    let mut f = fs::File::create_new(&path)?;
    writeln!(f, "{}", record("task_complete"))?;
    let src = Source::Turn(Turn {
        harness: Harness::Codex,
        from_session: sid,
        from_profile: None,
        transcript: None,
    });
    let mut cur = src.snapshot(h, None)?;
    let mut ev = Events::new()?;
    src.subscribe(h, &cur, &mut ev)?;
    writeln!(f, "{}", record("task_started"))?;
    writeln!(f, "{}", record("agent_message"))?;
    ensure!(ev.wait(Duration::from_secs(2))?);
    assert!(!src.check(h, &mut cur, 0, false)?);
    let mut first = record("task_complete");
    // A real terminal record can contain a large final response. A partial
    // write must not wake yet, and a complete one must not be discarded.
    first["payload"]["last_agent_message"] = json!("discard-me".repeat(450_000));
    write!(f, "{first}")?;
    assert!(!src.check(h, &mut cur, 0, false)?);
    let mut duplicate = first.clone();
    duplicate["payload"]["last_agent_message"] = json!("discard-me");
    writeln!(f, "\n{duplicate}")?;
    writeln!(f, "{}", record("turn_aborted"))?;
    assert!(src.check(h, &mut cur, 0, false)?);
    assert_eq!(cur.ending, Some(Ending::Completed));
    assert!(src.check(h, &mut cur, 0, false)?);
    assert_eq!(cur.ending, Some(Ending::Interrupted));
    assert!(!src.check(h, &mut cur, 0, false)?);
    assert!(!serde_json::to_string(&cur)?.contains("discard-me"));
    Ok(())
}

#[test]
fn antigravity_final_only_on_same_runtime() -> Result<()> {
    for (harness, folder) in [
        (Harness::Agy, "antigravity-cli"),
        (Harness::AgyIde, "antigravity-ide"),
        (Harness::AgyApp, "antigravity"),
    ] {
        let d = tempfile::tempdir()?;
        let sid = Uuid::new_v4().to_string();
        let root = d
            .path()
            .join(".gemini")
            .join(folder)
            .join("brain")
            .join(&sid)
            .join(".system_generated/logs");
        fs::create_dir_all(&root)?;
        let mut f = fs::File::create_new(root.join("transcript.jsonl"))?;
        let src = Source::Turn(Turn {
            harness,
            from_session: sid,
            from_profile: None,
            transcript: None,
        });
        let mut cur = src.snapshot(d.path(), None)?;
        writeln!(
            f,
            "{}",
            json!({"type":"PLANNER_RESPONSE","source":"MODEL","step_index":1,"status":"DONE","tool_calls":[{"name":"read_file"}],"content":"ignore"})
        )?;
        writeln!(
            f,
            "{}",
            json!({"type":"USER_INPUT","source":"MODEL","step_index":2,"status":"DONE","content":"ignore"})
        )?;
        assert!(!src.check(d.path(), &mut cur, 0, false)?);
        let done = json!({"type":"PLANNER_RESPONSE","source":"MODEL","step_index":3,"status":"DONE","content":"discard-me"});
        let mut huge = done.clone();
        huge["content"] = json!("z".repeat(130_000));
        writeln!(f, "{huge}\n{done}")?;
        assert!(src.check(d.path(), &mut cur, 0, false)?);
        assert!(!src.check(d.path(), &mut cur, 0, false)?);
        assert_eq!(cur.ending, Some(Ending::Completed));
        assert!(!serde_json::to_string(&cur)?.contains("discard-me"));
    }
    Ok(())
}

#[test]
fn claude_sidechains_tools_and_foreign_session_cannot_trigger() -> Result<()> {
    let d = tempfile::tempdir()?;
    let sid = Uuid::new_v4().to_string();
    let root = d.path().join(".claude/projects/example");
    fs::create_dir_all(&root)?;
    let file = root.join(format!("{sid}.jsonl"));
    let mut f = fs::File::create_new(&file)?;
    let mut src = Source::Turn(Turn {
        harness: Harness::Claude,
        from_session: sid.clone(),
        from_profile: None,
        transcript: Some(file),
    });
    src.normalize()?;
    let mut cur = src.snapshot(d.path(), None)?;
    let rec = |id: &str, side: bool, reason: &str| {
        json!({"type":"assistant","sessionId":id,"isSidechain":side,
            "message":{"role":"assistant","stop_reason":reason,"id":"msg-fixture","content":[{"type":"text","text":"discard-me"}]}})
    };
    writeln!(
        f,
        "{}\n{}",
        rec(&sid, true, "end_turn"),
        rec(&sid, false, "tool_use")
    )?;
    assert!(!src.check(d.path(), &mut cur, 0, false)?);
    writeln!(f, "{}", rec(&sid, false, "end_turn"))?;
    assert!(src.check(d.path(), &mut cur, 0, false)?);
    assert!(!serde_json::to_string(&cur)?.contains("discard-me"));
    writeln!(f, "{}", rec(&Uuid::new_v4().to_string(), false, "end_turn"))?;
    assert!(src.check(d.path(), &mut cur, 0, false).is_err());
    Ok(())
}

#[test]
fn hermes_reads_only_final_local_turns_and_fails_on_rebinding() -> Result<()> {
    let d = tempfile::tempdir()?;
    let dir = d.path().join(".hermes");
    fs::create_dir_all(&dir)?;
    let db = Connection::open(dir.join("state.db"))?;
    db.execute_batch("PRAGMA journal_mode=WAL;
      CREATE TABLE sessions(id TEXT,started_at REAL,source TEXT,archived INT);
      CREATE TABLE messages(id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,finish_reason TEXT,active INT);")?;
    let sid = format!("local-{}", "ab".repeat(32));
    db.execute("INSERT INTO sessions VALUES(?1,32.4,'oneshot',0)", [&sid])?;
    let add = |id: &str, role: &str, why: &str, active: i32| -> Result<()> {
        db.execute(
            "INSERT INTO messages(session_id,role,finish_reason,active) VALUES(?1,?2,?3,?4)",
            rusqlite::params![id, role, why, active],
        )?;
        Ok(())
    };
    add(&sid, "assistant", "stop", 1)?;
    let src = Source::Turn(Turn {
        harness: Harness::Hermes,
        from_session: sid.clone(),
        from_profile: None,
        transcript: None,
    });
    let mut c = src.snapshot(d.path(), None)?;
    let mut ev = Events::new()?;
    src.subscribe(d.path(), &c, &mut ev)?;
    add("other", "assistant", "stop", 1)?;
    add(&sid, "user", "stop", 1)?;
    add(&sid, "assistant", "tool_calls", 1)?;
    add(&sid, "assistant", "stop", 0)?;
    ensure!(ev.wait(Duration::from_secs(2))?);
    assert!(!src.check(d.path(), &mut c, 0, false)?);
    add(&sid, "assistant", "stop", 1)?;
    add(&sid, "assistant", "error", 1)?;
    assert!(src.check(d.path(), &mut c, 0, false)?);
    assert_eq!(c.ending, Some(Ending::Completed));
    assert!(src.check(d.path(), &mut c, 0, false)?);
    assert_eq!(c.ending, Some(Ending::Failed));
    assert!(!src.check(d.path(), &mut c, 0, false)?);
    db.execute_batch("UPDATE sessions SET started_at=99.0")?;
    assert!(src.check(d.path(), &mut c, 0, false).is_err());
    Ok(())
}

#[test]
fn hermes_turn_pins_one_named_profile_and_rejects_links() -> Result<()> {
    let d = tempfile::tempdir()?;
    let dir = d.path().join(".hermes/profiles/reviewer");
    fs::create_dir_all(&dir)?;
    let id = format!("local-{}", "dc".repeat(32));
    let db = Connection::open(dir.join("state.db"))?;
    db.execute_batch("CREATE TABLE sessions(id TEXT,started_at REAL,source TEXT,archived INT);
        CREATE TABLE messages(id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,finish_reason TEXT,active INT);")?;
    db.execute("INSERT INTO sessions VALUES(?1,1,'cli',0)", [&id])?;
    let mut source = Turn {
        harness: Harness::Hermes,
        from_profile: Some("reviewer".into()),
        from_session: id.clone(),
        transcript: None,
    };
    source.normalize()?;
    let mut c = source.snapshot(d.path())?;
    db.execute("INSERT INTO messages(session_id,role,finish_reason,active) VALUES(?1,'assistant','stop',1)",[&id])?;
    ensure!(source.check(d.path(), &mut c)? && c.ending == Some(Ending::Completed));
    std::os::unix::fs::symlink(&dir, dir.with_file_name("alias"))?;
    for name in ["alias", "../reviewer", "default", "missing"] {
        source.from_profile = Some(name.into());
        ensure!(source.snapshot(d.path()).is_err());
    }
    source.harness = Harness::Codex;
    ensure!(source.normalize().is_err());
    Ok(())
}
