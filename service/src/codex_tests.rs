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
        Some(dispatch::Outcome::State(Phase::NeedsHost))
    );
    watch.codex_idle_only = true;
    {
        let _guard = store.lock("state.lock")?;
        store.save(&watch)?;
    }
    assert_eq!(
        send_once(&store, &watch, expired, Delivery::Direct)?,
        Some(dispatch::Outcome::State(Phase::NeedsHost))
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
