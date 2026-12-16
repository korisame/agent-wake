use super::*;

pub(super) fn job() -> Job {
    Job {
        id: Uuid::new_v4().to_string(),
        session: Uuid::new_v4().to_string(),
        target: Target::Codex,
        codex_idle_only: false,
        agy_model: None,
        hermes: None,
        cwd: "/private/never-sent".into(),
        source: Source::Signal {
            name: "secret-marker".into(),
        },
        cursor: Cursor::default(),
        delivery: None,
        stop_after: None,
        since: 0,
        until: None,
        lifetime: None,
        phase: Phase::Dispatching,
        emitted: true,
        generation: 7,
        worker: 1,
        changed: 0,
        attempts: 0,
        retry: 0,
        fault: None,
        reader: None,
        case: Some("private-name".into()),
        runtime: Default::default(),
    }
}

#[test]
fn only_embedded_returns_need_the_original_browser_session() -> Result<()> {
    let mut j = job();
    let rule: agent_wake::handoff::Handoff = serde_json::from_value(json!({
        "pid": 42, "role": "button", "unique_window": true,
        "origin": "https://app.example.org", "ready": "Open project"
    }))?;
    j.source = Source::Handoff(Box::new(rule));
    j.source.normalize()?;
    for mode in [Delivery::Background, Delivery::Direct, Delivery::Local] {
        assert_eq!(destination(&j, mode), Some(mode));
    }
    let Source::Handoff(rule) = &mut j.source else {
        unreachable!()
    };
    rule.codex_iab = true;
    j.codex_idle_only = true;
    assert_eq!(
        destination(&j, Delivery::Background),
        Some(Delivery::Direct)
    );
    assert_eq!(destination(&j, Delivery::Direct), Some(Delivery::Direct));
    assert_eq!(destination(&j, Delivery::Local), None);
    let request = tool_request(&j);
    assert_eq!(request["params"]["threadId"], j.session);
    assert_eq!(request["params"]["input"], json!([]));
    let output = request["params"]["toolOutput"]["output"].as_str().unwrap();
    assert!(output.contains("handoff-verify"));
    assert!(!output.contains("Open project") && !output.contains("example.org"));
    Ok(())
}

#[test]
fn local_writer_lock_is_session_scoped_and_leaves_state_available() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = Store::new(tmp.path().canonicalize()?)?;
    let first = job();
    let another = job();
    let held = writer_gate(&store, &first)?.context("first writer gate")?;
    // Emulate a child between fork and exec without relying on timing.
    let inherited = held.duplicate()?;
    let name = format!(
        "codex-{}.lock",
        hex::encode(Sha256::digest(first.session.as_bytes()))
    );
    let peer = File::options().append(true).open(store.root.join(name))?;
    assert!(matches!(
        peer.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let second = writer_gate(&store, &another)?.context("second writer gate")?;
    let mut waiting = first.clone();
    waiting.codex_idle_only = true;
    assert!(writer_gate(&store, &waiting)?.is_none());
    {
        let _guard = store.lock("state.lock")?;
        store.save(&first)?;
    }
    current_dispatch(&store, &first)?;
    let mut stale = first.clone();
    stale.generation += 1;
    assert!(current_dispatch(&store, &stale).is_err());
    let mut invalid = first.clone();
    invalid.session = "bad session".into();
    assert!(writer_gate(&store, &invalid).is_err());
    drop(held);
    peer.try_lock()?;
    drop(inherited);
    // Releasing an old description must not unlock the current owner.
    let third = File::options().append(true).open(store.root.join(format!(
        "codex-{}.lock",
        hex::encode(Sha256::digest(first.session.as_bytes()))
    )))?;
    assert!(matches!(
        third.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(second);
    Ok(())
}

#[test]
fn rejects_direct_and_indirect_agent_loops() {
    use agent_wake::turn::{Harness, Turn};
    let a = Uuid::new_v4().to_string();
    let b = Uuid::new_v4().to_string();
    let c = Uuid::new_v4().to_string();
    let bind = |from: &str, to: &str| {
        let mut j = job();
        j.session = to.to_owned();
        j.source = Source::Turn(Turn {
            harness: Harness::Codex,
            from_session: from.to_owned(),
            from_profile: None,
            transcript: None,
        });
        j
    };
    assert!(bind(&a, &a).check_chain(&[]).is_err());
    assert!(
        bind(&c, &a)
            .check_chain(&[bind(&a, &b), bind(&b, &c)])
            .is_err()
    );
    assert!(bind(&a, &b).check_chain(&[bind(&b, &c)]).is_ok());
    let mut wait = bind(&c, &a);
    wait.target = Target::Wait;
    assert!(wait.check_chain(&[bind(&a, &b), bind(&b, &c)]).is_ok());
}

#[test]
fn no_free_text_in_either_input_and_no_source_leakage() {
    let j = job();
    let tool = tool_request(&j);
    assert_eq!(tool["method"], "turn/start");
    assert_eq!(tool["params"]["threadId"], j.session);
    assert_eq!(tool["params"]["input"], json!([]));
    let event = &tool["params"]["toolOutput"];
    assert_eq!(event["name"], "agent_wake");
    assert_eq!(event["retain"], false);
    assert!(
        event["output"]
            .as_str()
            .unwrap()
            .contains(&format!("{} | 7", j.id))
    );
    let cmd = skill_request(&j, Path::new("/installed/agent-wake/SKILL.md"));
    assert_eq!(cmd["method"], "thread/queue/add");
    assert_eq!(
        cmd["params"]["input"],
        json!([{"type":"skill","name":"agent-wake","path":"/installed/agent-wake/SKILL.md"}])
    );
    let q = cmd.to_string();
    assert!(!q.contains(&j.id) && !q.contains("Agent Wake |") && !q.contains("toolOutput"));
    for request in [q, tool.to_string()] {
        for excluded in [
            "never-sent",
            "private-name",
            "secret-marker",
            "approvalPolicy",
            "sandboxPolicy",
            "\"text\"",
        ] {
            assert!(!request.contains(excluded))
        }
    }
}

#[test]
fn only_an_exact_pre_turn_writer_conflict_can_queue() -> Result<()> {
    let j = job();
    let mut res = json!({"id":2,"error":{"message":format!("thread {} already has an active writer",j.session)}});
    assert_eq!(route(&res, &j.session)?, Route::Skill);
    assert!(route(&res, "wrong-session").is_err());
    res["error"]["message"] = json!("connection closed");
    assert!(route(&res, &j.session).is_err());
    res = json!({"id":2,"result":{"thread":{"status":{"type":"idle"},"id":j.session}}});
    assert_eq!(route(&res, &j.session)?, Route::Tool);
    assert!(route(&res, "wrong-session").is_err());
    res["result"]["thread"]["status"]["type"] = json!("active");
    assert!(route(&res, &j.session).is_err());
    Ok(())
}

#[test]
fn completion_requires_the_same_tool_event_thread_and_turn() -> Result<()> {
    let j = job();
    let mut receipt = Receipt::default();
    let start = json!({"id":3,"result":{"turn":{"id":"a","status":"inProgress"}}});
    let item = json!({"method":"item/completed","params":{"threadId":j.session,"turnId":"a","item":{"type":"functionCallOutput","name":"agent_wake","namespace":null,"output":event(&j)}}});
    let end = json!({"method":"turn/completed","params":{"threadId":j.session,"turn":{"id":"a","status":"completed","error":null}}});
    assert!(!receipt.observe(&start, &j)?);
    let mut other = item.clone();
    other["params"]["turnId"] = json!("b");
    assert!(!receipt.observe(&other, &j)?);
    other = item.clone();
    other["params"]["item"]["output"] = json!("unrelated");
    assert!(!receipt.observe(&other, &j)?);
    assert!(receipt.observe(&end, &j).is_err());
    assert!(!receipt.observe(&item, &j)?);
    let mut wrong = end.clone();
    wrong["params"]["threadId"] = json!("elsewhere");
    assert!(!receipt.observe(&wrong, &j)?);
    wrong = end.clone();
    wrong["params"]["turn"]["status"] = json!("failed");
    assert!(receipt.observe(&wrong, &j).is_err());
    assert!(receipt.observe(&end, &j)?);
    other = item;
    other["params"]["item"]["type"] = json!("userMessage");
    assert!(receipt.observe(&other, &j).is_err());
    Ok(())
}

#[test]
fn queued_skill_is_bound_to_exact_invocation_and_generation() -> Result<()> {
    let mut j = job();
    let path = Path::new("/installed/agent-wake/SKILL.md");
    let request = skill_request(&j, path);
    let mut reply = json!({"id":3,"result":{"queuedSubmission":{"id":"q","input":request["params"]["input"],"clientUserMessageId":request["params"]["clientUserMessageId"]}}});
    assert!(queue_confirmed(&reply, &request));
    reply["result"]["queuedSubmission"]["clientUserMessageId"] = json!("another-turn");
    assert!(!queue_confirmed(&reply, &request));
    let mut latest = json!({"items":[{"type":"userMessage","clientId":ticket(&j),"content":request["params"]["input"]}]});
    let key = selected_ticket(&latest, path)?;
    assert!(matches(&j, &j.session, &key));
    assert!(!matches(&j, "other", &key));
    let mut old = j.clone();
    old.id = Uuid::new_v4().to_string();
    assert!(!matches(&old, &j.session, &key));
    old = j.clone();
    old.until = Some(0);
    assert!(!matches(&old, &j.session, &key));
    j.phase = Phase::Queued;
    assert!(matches(&j, &j.session, &key));
    j.generation += 1;
    assert!(!matches(&j, &j.session, &key));
    assert!(selected_ticket(&latest, Path::new("/other")).is_err());
    latest["items"][0]["content"] = json!([{"type":"text","text":"agent-wake"}]);
    assert!(selected_ticket(&latest, path).is_err());
    Ok(())
}
#[test]
fn absent_legacy_or_writable_skill_cannot_start_a_chat() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join(".agents/skills/agent-wake/SKILL.md");
    fs::create_dir_all(path.parent().unwrap())?;
    assert!(skill_path(tmp.path()).is_err());
    fs::write(&path, "old skill")?;
    assert!(skill_path(tmp.path()).is_err());
    fs::write(&path, MARKER)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
    assert_eq!(skill_path(tmp.path())?, path);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666))?;
    assert!(skill_path(tmp.path()).is_err());
    Ok(())
}

#[test]
fn expired_turn_budget_returns_needs_host_without_opening_codex() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let store = Store::new(home.clone())?;
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir)?;
    let bin = home.join(".local/bin/codex");
    fs::create_dir_all(bin.parent().unwrap())?;
    let marker = home.join("codex-invoked");
    fs::write(
        &bin,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    )?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;
    let db = rusqlite::Connection::open(codex_dir.join("state_5.sqlite"))?;
    db.execute_batch("CREATE TABLE threads(id TEXT, archived INTEGER);")?;
    let mut watch = job();
    watch.cwd = home.clone();
    db.execute("INSERT INTO threads VALUES(?1, 0)", [&watch.session])?;
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }
    let expired = Instant::now() + Duration::from_secs(5);
    assert_eq!(
        send_once(&store, &watch, expired, Delivery::Background)?,
        Attempt::Done(dispatch::Outcome::State(Phase::NeedsHost))
    );
    watch.codex_idle_only = true;
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }
    assert_eq!(
        send_once(&store, &watch, expired, Delivery::Direct)?,
        Attempt::Done(dispatch::Outcome::State(Phase::NeedsHost))
    );
    assert!(
        !marker.exists(),
        "Codex CLI should not be spawned after turn budget expired"
    );
    Ok(())
}

#[test]
fn rearm_clears_stale_unfiltered_and_birth_metadata() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let store = Store::new(home.clone())?;
    let mut watch = job();
    watch.cwd = home;
    watch.phase = Phase::Failed;
    watch.reader = Some(std::process::id());
    watch.runtime.boot = recovery::boot()?.to_owned();
    watch.runtime.birth = Some(recovery::birth(std::process::id())?);
    watch.runtime.bridge = true;
    watch.runtime.unfiltered = true;
    let _guard = store.lock("state.lock")?;
    store.save(&watch)?;
    store.rearm(&mut watch)?;
    assert!(watch.reader.is_none());
    assert!(watch.runtime.birth.is_none());
    assert!(!watch.runtime.bridge);
    assert!(!watch.runtime.unfiltered);
    Ok(())
}

#[test]
fn turn_watch_preserves_completion_and_recovers_after_same_tick_rotation() -> Result<()> {
    use std::io::Write;

    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let sid = Uuid::new_v4().to_string();
    let sessions = home.join(".codex/sessions/2026/01/01");
    fs::create_dir_all(&sessions)?;
    let rollout = sessions.join(format!("rollout-2026-01-01T00-00-00-{sid}.jsonl"));
    let db = rusqlite::Connection::open(home.join(".codex/state_5.sqlite"))?;
    db.execute_batch("CREATE TABLE threads(id TEXT, rollout_path TEXT, archived INTEGER)")?;
    db.execute(
        "INSERT INTO threads VALUES(?1, ?2, 0)",
        [&sid, rollout.to_str().unwrap()],
    )?;
    let done = || {
        json!({
            "type": "event_msg",
            "payload": {"type": "task_complete", "turn_id": Uuid::new_v4().to_string()}
        })
    };
    fs::write(&rollout, format!("{}\n", done()))?;

    let mut turn_watch = new_turn_watch(&home, &sid);
    assert!(turn_watch.is_some());

    // Replace the rollout file with a fresh inode before the tick so recovery
    // re-snapshots onto the new inode while preserving the same-tick completion.
    let replacement = sessions.join(format!("rollout-2026-01-01T00-00-00-{sid}.tmp"));
    fs::write(&replacement, "")?;
    fs::rename(&replacement, &rollout)?;

    let mut changes = Events::new()?;
    let mut call = 0u32;
    let completed = observe_turn_watch_with(&home, &sid, &mut turn_watch, &mut changes, |_, _| {
        call += 1;
        if call == 1 {
            Ok(true)
        } else {
            anyhow::bail!("rollout rotated mid-tick")
        }
    });
    assert!(
        completed,
        "completion observed before same-tick rollout error must not be dropped"
    );
    assert!(
        turn_watch.is_some(),
        "turn_watch must re-snapshot onto replacement inode on the same tick"
    );

    let mut file = File::options().append(true).open(&rollout)?;
    writeln!(file, "{}", done())?;
    file.flush()?;
    assert!(
        changes.wait(Duration::from_secs(2))?,
        "changes was not subscribed to replacement rollout inode"
    );
    let mut changes2 = Events::new()?;
    assert!(observe_turn_watch(
        &home,
        &sid,
        &mut turn_watch,
        &mut changes2
    ));
    Ok(())
}

#[test]
fn transient_sqlite_errors_retry_while_permanent_failures_need_host() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let store = Store::new(home.clone())?;
    let bin = home.join(".local/bin/codex");
    fs::create_dir_all(bin.parent().unwrap())?;
    fs::write(&bin, "#!/bin/sh\nexit 1\n")?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;

    let mut watch = job();
    watch.cwd = home.clone();
    watch.case = None;
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }
    dispatch::validate_codex_prereqs(&home, &watch)?;

    let future = Instant::now() + Duration::from_secs(120);
    // Missing state_5.sqlite is a transient SQLite error: Direct (non-idle-only),
    // Background, Local, and idle-only Direct must all return Retry instead of
    // immediate NeedsHost.
    assert_eq!(
        send_once(&store, &watch, future, Delivery::Direct)?,
        Attempt::Retry
    );
    assert_eq!(
        send_once(&store, &watch, future, Delivery::Background)?,
        Attempt::Retry
    );
    assert_eq!(
        send_once(&store, &watch, future, Delivery::Local)?,
        Attempt::Retry
    );
    watch.codex_idle_only = true;
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }
    assert_eq!(
        send_once(&store, &watch, future, Delivery::Direct)?,
        Attempt::Retry
    );

    // A confirmed archived thread (codex_thread_active == Ok(false)) is permanent:
    // all modes must fail immediately to NeedsHost.
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir)?;
    let db = rusqlite::Connection::open(codex_dir.join("state_5.sqlite"))?;
    db.execute_batch("CREATE TABLE threads(id TEXT, archived INTEGER);")?;
    db.execute("INSERT INTO threads VALUES(?1, 1)", [&watch.session])?;
    assert_eq!(
        send_once(&store, &watch, future, Delivery::Direct)?,
        Attempt::Done(dispatch::Outcome::State(Phase::NeedsHost))
    );
    watch.codex_idle_only = false;
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }
    assert_eq!(
        send_once(&store, &watch, future, Delivery::Direct)?,
        Attempt::Done(dispatch::Outcome::State(Phase::NeedsHost))
    );
    assert_eq!(
        send_once(&store, &watch, future, Delivery::Background)?,
        Attempt::Done(dispatch::Outcome::State(Phase::NeedsHost))
    );

    // Active thread but missing cwd (permanent prereq failure) -> NeedsHost.
    db.execute(
        "UPDATE threads SET archived = 0 WHERE id = ?1",
        [&watch.session],
    )?;
    let mut missing_cwd = watch.clone();
    missing_cwd.cwd = home.join("missing-dir");
    {
        let _guard = store.lock("state.lock")?;
        store.save(&missing_cwd)?;
    }
    assert_eq!(
        send_once(&store, &missing_cwd, future, Delivery::Direct)?,
        Attempt::Done(dispatch::Outcome::State(Phase::NeedsHost))
    );
    assert_eq!(
        send_once(&store, &missing_cwd, future, Delivery::Background)?,
        Attempt::Done(dispatch::Outcome::State(Phase::NeedsHost))
    );

    // Stale watch (current_dispatch error) -> NeedsHost.
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }
    let mut stale = watch.clone();
    stale.generation += 1;
    assert_eq!(
        send_once(&store, &stale, future, Delivery::Direct)?,
        Attempt::Done(dispatch::Outcome::State(Phase::NeedsHost))
    );
    assert_eq!(
        send_once(&store, &stale, future, Delivery::Background)?,
        Attempt::Done(dispatch::Outcome::State(Phase::NeedsHost))
    );

    // dispatch::send for non-Codex targets maps pre-adapter validation failure
    // cleanly to Ok(State(NeedsHost)) instead of Err (which deliver maps to Uncertain).
    let mut agy_job = watch.clone();
    agy_job.target = Target::Agy;
    agy_job.cwd = home.join("missing-dir");
    assert_eq!(
        dispatch::send(&home, &agy_job)?,
        dispatch::Outcome::State(Phase::NeedsHost)
    );
    Ok(())
}

#[test]
fn non_idle_only_writer_gates_are_nonblocking_and_respect_expiry_and_budget() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let store = Store::new(home.clone())?;
    let bin = home.join(".local/bin/codex");
    fs::create_dir_all(bin.parent().unwrap())?;
    fs::write(&bin, "#!/bin/sh\nexit 1\n")?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;

    let mut watch = job();
    watch.codex_idle_only = false;
    watch.cwd = home.clone();
    watch.case = None;
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }
    let future = Instant::now() + Duration::from_secs(120);

    // Contended writer_gate must return LockBusy immediately (never block) even
    // when codex_idle_only == false.
    let held_writer = writer_gate(&store, &watch)?.context("acquire writer_gate")?;
    assert!(writer_gate(&store, &watch)?.is_none());
    assert_eq!(
        send_once(&store, &watch, future, Delivery::Direct)?,
        Attempt::LockBusy
    );
    assert_eq!(
        send_once(&store, &watch, future, Delivery::Background)?,
        Attempt::LockBusy
    );

    // Contended writer_gate still honors expired turn budget immediately.
    let expired_budget = Instant::now() + Duration::from_secs(5);
    assert_eq!(
        send_once(&store, &watch, expired_budget, Delivery::Direct)?,
        Attempt::Done(dispatch::Outcome::State(Phase::NeedsHost))
    );

    // Contended non-idle-only codex::send honors job.until cleanly instead of
    // blocking indefinitely on flock.
    watch.until = Some(now() + 1);
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }
    let started = Instant::now();
    assert_eq!(
        send(&home, &watch)?,
        dispatch::Outcome::State(Phase::Expired)
    );
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "contended send took too long to expire ({:?})",
        started.elapsed()
    );
    drop(held_writer);

    // Contended original_writer_gate must also return LockBusy immediately when
    // codex_idle_only == false.
    watch.until = None;
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }
    let held_original =
        original_writer_gate(&store, &watch.session)?.context("acquire original_writer_gate")?;
    assert!(original_writer_gate(&store, &watch.session)?.is_none());
    assert_eq!(
        send_once(&store, &watch, future, Delivery::Direct)?,
        Attempt::LockBusy
    );
    drop(held_original);
    Ok(())
}

#[test]
fn prepare_defers_on_stop_and_drops_rpc_cleanly_on_post_resume_sqlite_failure() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let store = Store::new(home.clone())?;
    let bin = home.join(".local/bin/codex");
    fs::create_dir_all(bin.parent().unwrap())?;
    fs::write(&bin, "#!/bin/sh\nexit 1\n")?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;

    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir)?;
    let db_path = codex_dir.join("state_5.sqlite");
    let db = rusqlite::Connection::open(&db_path)?;
    db.execute_batch("CREATE TABLE threads(id TEXT, archived INTEGER);")?;
    let mut watch = job();
    watch.cwd = home.clone();
    watch.case = None;
    db.execute("INSERT INTO threads VALUES(?1, 0)", [&watch.session])?;
    drop(db);
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }

    // SIGTERM arriving during Rpc::open failure must defer instead of NeedsHost.
    let stop_now = std::cell::Cell::new(false);
    assert!(matches!(
        prepare_with(
            &store,
            &watch,
            || {
                stop_now.set(true);
                anyhow::bail!("interrupted by SIGTERM")
            },
            || stop_now.get(),
        ),
        Prepared::Defer
    ));
    // Without stopping, Rpc::open failure maps to NeedsHost.
    assert!(matches!(
        prepare_with(&store, &watch, || anyhow::bail!("broken codex"), || false,),
        Prepared::NeedsHost
    ));

    // Transient state_5.sqlite outage AFTER Rpc::open + thread/resume succeeds
    // must drop Rpc cleanly (closing stdin and waiting for clean exit) and
    // return Prepared::Retry so the writer is released before retrying.
    let fake = home.join("fake-codex-resume.sh");
    let backup = codex_dir.join("state_5.sqlite.moved");
    let eof_marker = home.join("resume-clean-eof");
    fs::write(
        &fake,
        format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"id":1,"result":{{"codexHome":"%s"}}}}\n' "$CODEX_HOME"
      ;;
    *'"method":"thread/resume"'*)
      mv '{db}' '{bak}'
      printf '{{"id":2,"result":{{"thread":{{"id":"{sid}","status":{{"type":"idle"}}}}}}}}\n'
      ;;
  esac
done
touch '{eof}'
"#,
            db = db_path.display(),
            bak = backup.display(),
            sid = watch.session,
            eof = eof_marker.display(),
        ),
    )?;
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700))?;

    let result = prepare_with(
        &store,
        &watch,
        || Rpc::open_program(&fake, &store.home, &watch.cwd),
        || false,
    );
    assert!(
        matches!(result, Prepared::Retry),
        "post-resume transient SQLite failure should return Retry"
    );
    assert!(
        eof_marker.exists(),
        "Rpc::drop must cleanly close stdin and reap app-server before returning Retry"
    );
    fs::rename(&backup, &db_path)?;

    // Stopping right after Rpc::open must also defer without calling thread/resume.
    let mut checks = 0u32;
    let res = prepare_with(
        &store,
        &watch,
        || Rpc::open_program(&fake, &store.home, &watch.cwd),
        || {
            checks += 1;
            checks >= 3
        },
    );
    assert!(matches!(res, Prepared::Defer));
    assert!(db_path.exists(), "thread/resume ran despite stopping()");
    Ok(())
}

#[test]
fn pre_spawn_hermes_and_agy_errors_return_needs_host_not_uncertain() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let _store = Store::new(home.clone())?;

    // Hermes target whose state.db is absent fails pre-spawn with NeedsHost, not Err.
    let mut hermes_job = job();
    hermes_job.target = Target::Hermes;
    hermes_job.session = format!("local-{}", "ab".repeat(32));
    hermes_job.cwd = home.clone();
    hermes_job.case = None;
    assert_eq!(
        dispatch::send(&home, &hermes_job)?,
        dispatch::Outcome::State(Phase::NeedsHost)
    );

    // Agy target with valid binary & conversation DB, but unreadable/missing
    // brief (failing agy::Transfer::create before spawn) returns NeedsHost, not Err.
    let agy_bin = home.join(".local/bin/agy");
    fs::create_dir_all(agy_bin.parent().unwrap())?;
    fs::write(&agy_bin, "#!/bin/sh\nexit 0\n")?;
    fs::set_permissions(&agy_bin, fs::Permissions::from_mode(0o700))?;
    let conv_dir = home.join(".gemini/antigravity-cli/conversations");
    fs::create_dir_all(&conv_dir)?;
    let mut agy_job = job();
    agy_job.target = Target::Agy;
    agy_job.cwd = home.clone();
    agy_job.case = Some("private-case".into());
    fs::write(conv_dir.join(format!("{}.db", agy_job.session)), b"")?;
    let briefs = home.join("Library/Application Support/Agent Wake/briefs");
    fs::create_dir_all(&briefs)?;
    fs::set_permissions(&briefs, fs::Permissions::from_mode(0o700))?;
    let brief = briefs.join("private-case.md");
    fs::write(&brief, b"brief")?;
    // Mode 0o000 passes symlink_metadata() validation (mode & 0o077 == 0)
    // but fails open() inside agy::Transfer::create before spawning agy.
    fs::set_permissions(&brief, fs::Permissions::from_mode(0o000))?;
    let outcome = dispatch::send(&home, &agy_job)?;
    fs::set_permissions(&brief, fs::Permissions::from_mode(0o600))?;
    assert_eq!(outcome, dispatch::Outcome::State(Phase::NeedsHost));
    Ok(())
}
