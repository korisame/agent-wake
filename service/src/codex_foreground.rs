//! A persistent Codex turn can already be blocked in the CLI for this event.
//! The claim and the dispatch decision are serialized by state.lock. Nobody
//! holds that lock across a wait or a call to the app server.
use super::*;

fn name(job: &Job) -> String {
    format!("await-{}.lock", ticket(job))
}

fn owner(job: &Job, generation: Option<u32>, session: Option<&str>) -> bool {
    matches!(job.target, Target::Codex | Target::AgyApp)
        && generation == Some(job.generation)
        && session == Some(job.session.as_str())
}

fn session_for_target(target: Target) -> Option<String> {
    match target {
        Target::Codex => std::env::var("CODEX_THREAD_ID").ok(),
        Target::AgyApp => std::env::var("ANTIGRAVITY_CONVERSATION_ID").ok(),
        _ => None,
    }
}

pub(crate) fn wait(store: &Store, id: &str, timeout: u64, generation: Option<u32>) -> Result<Job> {
    let target = {
        let _state = store.lock("state.lock")?;
        store.get(id)?.target
    };
    let session = session_for_target(target);
    wait_for(store, id, timeout, generation, session.as_deref())
}

fn wait_for(
    store: &Store,
    id: &str,
    timeout: u64,
    generation: Option<u32>,
    session: Option<&str>,
) -> Result<Job> {
    if timeout == 0 || generation.is_none() || session.is_none() {
        return store.wait(id, timeout, false, generation);
    }
    let claim = {
        let _state = store.lock("state.lock")?;
        let job = store.get(id)?;
        job.check_generation(generation)?;
        if owner(&job, generation, session) && job.phase.active() && job.phase != Phase::NeedsHost {
            let key = name(&job);
            let held = store
                .try_lock(&key)?
                .context("another Codex waiter owns this generation")?;
            Some((key, held))
        } else {
            None
        }
    };
    let result = store.wait(id, timeout, false, generation);
    if let Some((key, held)) = claim {
        let _state = store.lock("state.lock")?;
        // Only the owner unlinks its file. All opens use the same state
        // lock and a nonblocking probe, so no one can wait on an old inode.
        let _ = fs::remove_file(store.root.join(key));
        drop(held);
        // A commit racing the last timed wait beats the timeout. If we
        // withdraw first, the adapter will take the normal delivery path.
        if result.is_err()
            && let Ok(job) = store.get(id)
            && owner(&job, generation, session)
            && job.phase == Phase::Matched
        {
            return Ok(job);
        }
    }
    result
}

pub(crate) fn deliver(store: &Store, job: &Job) -> Result<bool> {
    let _state = store.lock("state.lock")?;
    if !matches!(job.target, Target::Codex | Target::AgyApp)
        || job.phase != Phase::Dispatching
        || job.until.is_some_and(|end| end <= now())
        || store.get(&job.id)? != *job
    {
        return Ok(false);
    }
    let key = name(job);
    if !store.root.join(&key).try_exists()? {
        return Ok(false);
    }
    if let Some(_abandoned) = store.try_lock(&key)? {
        // The OS released the lock when the foreground process disappeared.
        let _ = fs::remove_file(store.root.join(key));
        return Ok(false);
    }
    let mut hit = job.clone();
    hit.emitted = true;
    hit.phase = Phase::Matched;
    hit.changed = now();
    store.save(&hit)?;
    Ok(true)
}

// An event can beat the caller to await. On explicit acknowledgement,
// retire only our own unedited, still-pending delivery. The generation's
// state transition is already committed and must never be repeated.
pub(crate) fn acknowledge(store: &Store, job: &Job, generation: Option<u32>) {
    if job.phase != Phase::Queued
        || !owner(
            job,
            generation,
            std::env::var("CODEX_THREAD_ID").ok().as_deref(),
        )
    {
        return;
    }
    if let Some(id) = &job.runtime.codex_submission
        && retire(store, job, id).is_err()
    {
        eprintln!("watch updated; could not confirm removal of its pending Codex skill");
    }
}

fn unchanged(row: &Value, job: &Job, path: &Path, id: &str) -> bool {
    let mut expected = json!({"id":id,"clientUserMessageId":ticket(job),"input":skill_input(path)});
    if row.get("responsesapiClientMetadata").is_some() {
        expected["responsesapiClientMetadata"] = Value::Null;
    }
    row == &expected
}

fn pending(rpc: &mut Rpc, seq: &mut u32, job: &Job, path: &Path, id: &str) -> Result<bool> {
    let mut cursor = Value::Null;
    for _ in 0..16 {
        *seq += 1;
        rpc.write(&json!({"id":seq,"method":"thread/queue/list","params":{
            "threadId": job.session, "cursor":cursor, "limit":100
        }}))?;
        let msg = rpc.response(*seq)?;
        ensure!(msg["error"].is_null(), "queue unavailable");
        let rows = msg["result"]["data"].as_array().context("missing queue")?;
        let mut found = rows.iter().filter(|row| row["id"] == id);
        if let Some(row) = found.next() {
            ensure!(found.next().is_none(), "ambiguous submission");
            return Ok(unchanged(row, job, path, id));
        }
        cursor = msg["result"]["nextCursor"].clone();
        if cursor.is_null() {
            return Ok(false);
        }
        ensure!(cursor.is_string(), "invalid queue cursor");
    }
    bail!("queue scan limit")
}

fn retire(store: &Store, job: &Job, id: &str) -> Result<()> {
    let path = skill_path(&store.home)?;
    let mut rpc = Rpc::open(&store.home, &store.root)?;
    let mut seq = 1;
    if pending(&mut rpc, &mut seq, job, &path, id)? {
        seq += 1;
        rpc.write(&json!({"id":seq,"method":"thread/queue/delete","params":{
            "threadId":job.session,"queuedSubmissionId":id
        }}))?;
        let msg = rpc.response(seq)?;
        ensure!(
            msg["error"].is_null() && msg["result"]["deleted"].is_boolean(),
            "queue acknowledgement missing"
        );
        ensure!(
            !pending(&mut rpc, &mut seq, job, &path, id)?,
            "still queued"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::tests::job;

    #[test]
    fn wait_is_scoped_to_target_session_watch_and_generation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().canonicalize()?)?;
        let j = job();
        let session = Some(j.session.as_str());
        let gen_id = Some(j.generation);
        assert!(owner(&j, gen_id, session));
        assert!(!owner(&j, None, session));
        assert!(!owner(&j, gen_id, None));
        assert!(!owner(&j, gen_id, Some("other")));
        assert!(!owner(&j, Some(j.generation + 1), session));
        let mut other = j.clone();
        other.target = Target::Wait;
        assert!(!owner(&other, gen_id, session));
        let mut agy = j.clone();
        agy.target = Target::AgyApp;
        assert!(owner(&agy, gen_id, session));
        assert!(!owner(&agy, gen_id, Some("other")));
        store.save(&j)?;
        assert!(wait_for(&store, &j.id, 0, gen_id, session).is_err());
        assert!(!store.root.join(name(&j)).exists());
        let prior = store.try_lock(&name(&j))?.unwrap();
        assert!(wait_for(&store, &j.id, 1, gen_id, session).is_err());
        other = j.clone();
        other.generation += 1;
        store.save(&other)?;
        assert!(!deliver(&store, &j)?);
        assert!(!deliver(&store, &other)?);
        store.save(&j)?;
        drop(prior);
        assert!(!deliver(&store, &j)?);
        assert!(!store.root.join(name(&j)).exists());
        Ok(())
    }

    #[test]
    fn waiting_turn_receives_a_single_durable_match() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().canonicalize()?)?;
        let j = job();
        store.save(&j)?;
        let waiter = std::thread::spawn({
            let (store, j) = (store.clone(), j.clone());
            move || wait_for(&store, &j.id, 5, Some(j.generation), Some(&j.session))
        });
        let end = Instant::now() + Duration::from_secs(4);
        while !store.root.join(name(&j)).try_exists()? {
            ensure!(Instant::now() < end, "waiter setup");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(deliver(&store, &j)?);
        let matched = waiter.join().unwrap()?;
        assert_eq!(matched.phase, Phase::Matched);
        assert!(matched.emitted && matched.awaiting_review());
        assert_eq!(store.get(&j.id)?, matched);
        assert!(!deliver(&store, &j)?);
        assert!(!store.root.join(name(&j)).exists());
        Ok(())
    }

    #[test]
    fn queued_user_edits_and_foreign_receipts_survive() {
        let j = job();
        let path = Path::new("/example/agent-wake/SKILL.md");
        let mut row =
            json!({"id":"owned","clientUserMessageId":ticket(&j),"input":skill_input(path)});
        assert!(unchanged(&row, &j, path, "owned"));
        row["responsesapiClientMetadata"] = Value::Null;
        assert!(unchanged(&row, &j, path, "owned"));
        assert!(!unchanged(&row, &j, path, "other"));
        assert!(!unchanged(&row, &j, Path::new("/other"), "owned"));
        let mut other = j.clone();
        other.generation += 1;
        assert!(!unchanged(&row, &other, path, "owned"));
        assert!(!unchanged(&row, &job(), path, "owned"));
        row["responsesapiClientMetadata"] = json!({"client":"edited"});
        assert!(!unchanged(&row, &j, path, "owned"));
        row["responsesapiClientMetadata"] = Value::Null;
        row["input"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"text","text":"keep"}));
        assert!(!unchanged(&row, &j, path, "owned"));
    }
}
