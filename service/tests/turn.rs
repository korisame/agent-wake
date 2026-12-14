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
