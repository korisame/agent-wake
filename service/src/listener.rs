//! Local launchd event loop. Coordinate readers and dispatch each generation once.
use super::*;
use std::os::unix::net::UnixStream;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
static STOP: AtomicBool = AtomicBool::new(false);
static STOP_SIGNAL: Mutex<Option<Arc<UnixStream>>> = Mutex::new(None);
extern "C" fn stop(_: i32) {
    STOP.store(true, Ordering::Relaxed);
}
pub(crate) fn stopping() -> bool {
    STOP.load(Ordering::Relaxed)
}
pub(crate) fn install_stop_handler() -> Result<()> {
    STOP.store(false, Ordering::Relaxed);
    for signal in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: valid signal number and C handler performing only an atomic store.
        let previous = unsafe { libc::signal(signal, stop as *const () as libc::sighandler_t) };
        ensure!(previous != libc::SIG_ERR, "cannot install stop handler");
    }
    Ok(())
}
pub(crate) fn stop_signal() -> Option<Arc<UnixStream>> {
    STOP_SIGNAL.lock().ok().and_then(|g| g.clone())
}
struct StopChannel(Option<UnixStream>);
impl StopChannel {
    fn open() -> Result<Self> {
        let (rx, tx) = UnixStream::pair()?;
        rx.set_nonblocking(true)?;
        if let Ok(mut slot) = STOP_SIGNAL.lock() {
            *slot = Some(Arc::new(rx));
        }
        Ok(Self(Some(tx)))
    }
    fn notify(&mut self) {
        self.0.take();
    }
}
impl Drop for StopChannel {
    fn drop(&mut self) {
        self.0.take();
        if let Ok(mut slot) = STOP_SIGNAL.lock() {
            *slot = None;
        }
    }
}
fn new_codex_turn(home: &Path, session: &str) -> Option<(agent_wake::turn::Turn, Cursor)> {
    let turn = agent_wake::turn::Turn {
        harness: agent_wake::turn::Harness::Codex,
        from_session: session.to_owned(),
        from_profile: None,
        transcript: None,
    };
    turn.snapshot(home).ok().map(|cursor| (turn, cursor))
}
fn observe_codex_turn(
    home: &Path,
    session: &str,
    codex_turns: &mut HashMap<String, (agent_wake::turn::Turn, Cursor)>,
    ev: &mut Events,
) -> bool {
    let mut drop_turn = false;
    let mut completed = false;
    if let Some((turn, cursor)) = codex_turns.get_mut(session) {
        if turn.subscribe(home, cursor, ev).is_ok() {
            loop {
                match turn.check(home, cursor) {
                    Ok(true) => completed = true,
                    Ok(false) => break,
                    Err(_) => {
                        drop_turn = true;
                        break;
                    }
                }
            }
        } else {
            drop_turn = true;
        }
    }
    if drop_turn {
        codex_turns.remove(session);
        // Re-snapshot and subscribe on the same tick after rollout rotation or
        // truncation so publication does not go blind for up to 30 seconds.
        if let Some((turn, cursor)) = new_codex_turn(home, session)
            && turn.subscribe(home, &cursor, ev).is_ok()
        {
            codex_turns.insert(session.to_owned(), (turn, cursor));
        }
    }
    completed
}
fn should_defer_dispatch(stopping: bool, busy: &HashSet<String>, session: &str) -> bool {
    stopping || busy.contains(session) || busy.len() >= 4
}

pub(super) fn serve(store: Store) -> Result<()> {
    let _owner = store.lock("service.lock")?;
    let mut stop_channel = StopChannel::open()?;
    install_stop_handler()?;
    let pid = std::process::id();
    let mut settle = None::<Instant>;
    let mut candidates = artifact::Candidates::default();
    let mut leases: HashMap<App, Lease> = HashMap::new();
    let mut workers: HashMap<(String, u32), worker::Worker> = HashMap::new();
    let mut publishers: HashMap<String, worker::Worker> = HashMap::new();
    let mut publication_retries = HashMap::<String, (u32, Instant)>::new();
    let mut codex_turns = HashMap::<String, (agent_wake::turn::Turn, Cursor)>::new();
    {
        let _guard = store.lock("state.lock")?;
        store.repair()?;
        recovery::note_start(&store)?;
    }
    while !STOP.load(Ordering::Relaxed) {
        let mut ev = Events::new()?;
        ev.cancellation(libc::SIGTERM)?;
        ev.cancellation(libc::SIGINT)?;
        ev.watch(&store.folder(true))?;
        ev.watch(&codex::outbox(&store))?;
        let mut finished = Vec::new();
        for (key, worker) in &workers {
            if !worker.running(&ev)? {
                finished.push(key.clone());
            }
        }
        for key in finished {
            if let Some(worker) = workers.remove(&key) {
                worker.join();
            }
        }
        let mut finished = Vec::new();
        for (id, worker) in &publishers {
            if !worker.running(&ev)? {
                finished.push(id.clone());
            }
        }
        for id in finished {
            if let Some(worker) = publishers.remove(&id) {
                worker.join();
            }
            if let Some(retries) = publication_retries.get_mut(&id) {
                let delay = Duration::from_secs((1 << retries.0).min(30));
                retries.1 = Instant::now() + delay;
                retries.0 = (retries.0 + 1).min(5);
            }
        }
        let queued = codex::queued_reports(&store, true)?;
        publication_retries.retain(|id, _| queued.iter().any(|report| &report.id == id));
        codex_turns.retain(|session, _| queued.iter().any(|report| &report.session == session));
        let mut started_publisher = false;
        let mut next_publication = None::<Instant>;
        let mut writer_releases = HashMap::new();
        let mut seen = HashSet::new();
        for report in queued {
            if !seen.insert(report.session.clone()) {
                continue;
            }
            let active_publisher = publishers
                .values()
                .any(|worker| worker.session == report.session);
            if !codex_turns.contains_key(&report.session)
                && let Some(entry) = new_codex_turn(&store.home, &report.session)
            {
                codex_turns.insert(report.session.clone(), entry);
            }
            if active_publisher {
                continue;
            }
            // Wake publication as soon as the occupied Codex thread records a
            // completed or aborted turn instead of sleeping for the fallback backoff.
            let completed =
                observe_codex_turn(&store.home, &report.session, &mut codex_turns, &mut ev);
            if completed && let Some(retries) = publication_retries.get_mut(&report.id) {
                *retries = (0, Instant::now());
            }
            if publishers.len() >= 4 {
                continue;
            }
            let retries = publication_retries
                .entry(report.id.clone())
                .or_insert((0, Instant::now()));
            let now = Instant::now();
            if retries.1 > now {
                // Desktop can retain its writer long after task_complete.
                // An unlock only shortens the backoff for that exact report.
                // The normal queue, resume and receipt checks still apply.
                let lock = store
                    .home
                    .join(".codex/thread-writer-locks")
                    .join(format!("{}.lock", report.session));
                if let Ok(key) = ev.watch_unlock(&lock) {
                    writer_releases.insert(key, report.id);
                }
                next_publication =
                    Some(next_publication.map_or(retries.1, |next| next.min(retries.1)));
                continue;
            }
            if STOP.load(Ordering::Relaxed) {
                break;
            }
            let id = report.id.clone();
            let s = store.clone();
            let publisher = worker::Worker::spawn(report.session.clone(), move || {
                if codex::deliver_report(&s, &report).is_err() {
                    notify_issue();
                }
            })?;
            publishers.insert(id, publisher);
            started_publisher = true;
        }
        let jobs = {
            let _guard = store.lock("state.lock")?;
            match store.jobs(true) {
                Ok(jobs) => jobs,
                Err(_) => {
                    store.repair()?;
                    store.jobs(true)?
                }
            }
        };
        candidates.begin(&jobs);
        let required: HashSet<_> = jobs
            .iter()
            .filter(|j| {
                !matches!(j.phase, Phase::Dispatching | Phase::NeedsHost)
                    && j.reader.is_none()
                    && j.runtime.boot == recovery::boot().unwrap_or_default()
            })
            .filter_map(|j| j.source.app())
            .collect();
        leases.retain(|a, _| required.contains(a));
        if jobs.is_empty()
            && workers.is_empty()
            && publishers.is_empty()
            && next_publication.is_none()
        {
            break;
        }
        if STOP.load(Ordering::Relaxed) {
            break;
        }
        let has_beeper = required.contains(&App::Beeper);
        let mut wait = if started_publisher { 0 } else { 86400 * 30 };
        let mut down = HashMap::new();
        let mut busy: HashSet<_> = workers
            .values()
            .chain(publishers.values())
            .map(|worker| worker.session.clone())
            .collect();
        busy.extend(
            jobs.iter()
                .filter(|j| j.reader.is_some() && j.phase == Phase::Dispatching)
                .map(|j| j.session.clone()),
        );
        for a in required {
            if !leases.contains_key(&a)
                && jobs
                    .iter()
                    .any(|j| j.source.app() == Some(a) && j.retry <= now())
            {
                match a.acquire(&store.home) {
                    Ok(l) => {
                        leases.insert(a, l);
                    }
                    Err(_) => {
                        down.insert(a, "client session");
                    }
                }
            }
            if let Some(l) = leases.get(&a)
                && !l.alive(&ev)
            {
                leases.remove(&a);
                down.insert(a, "client process");
            }
        }
        let mut matches = Vec::new();
        for mut j in jobs {
            if STOP.load(Ordering::Relaxed) {
                break;
            }
            let original = j.clone();
            let mut dispatch = false;
            let t = now();
            if j.phase == Phase::Dispatching {
                if recovery::alive(&j, &ev) && t < j.changed + 950 {
                    wait = wait.min(j.changed + 950 - t);
                    continue;
                }
                if j.worker == pid && workers.contains_key(&(j.id.clone(), j.generation)) {
                    continue;
                }
                j.phase = Phase::Uncertain;
            } else if j.until.is_some_and(|x| x <= t) {
                j.phase = Phase::Expired;
            } else if j.needs_original_page() && !recovery::alive(&j, &ev) {
                // Reattaching to the selected tab after a crash or login may
                // select a different account. Require a fresh explicit pin.
                j.phase = Phase::Failed;
                j.reader = None;
                j.runtime.birth = None;
                j.runtime.bridge = false;
                j.runtime.unfiltered = false;
                j.fault = Some("original handoff reader lost, check the page".into());
            } else if j.runtime.boot != recovery::boot()? {
                if !STOP.load(Ordering::Relaxed) {
                    let _guard = store.lock("state.lock")?;
                    if store.get(&j.id).ok().as_ref() == Some(&original) {
                        recovery::replace(&store, &j)?;
                    }
                }
                continue;
            } else if j.phase == Phase::NeedsHost {
                if let Some(x) = j.until {
                    wait = wait.min(x - t)
                }
                if j.worker != pid && !STOP.load(Ordering::Relaxed) {
                    let _guard = store.lock("state.lock")?;
                    if store.get(&j.id).ok().as_ref() == Some(&original) {
                        j.worker = pid;
                        store.save(&j)?;
                    }
                }
                continue;
            } else if j.reader.is_some()
                && !recovery::alive(&j, &ev)
                && !(j.target == Target::Wait && j.emitted)
            {
                if j.retry > t {
                    wait = wait.min(j.retry - t);
                    continue;
                }
                if j.runtime.failures < 4 {
                    if !STOP.load(Ordering::Relaxed) {
                        let _guard = store.lock("state.lock")?;
                        if store.get(&j.id).ok().as_ref() == Some(&original) {
                            let failures = j.runtime.failures;
                            recovery::reset(&mut j, recovery::boot()?);
                            j.runtime.failures = failures + 1;
                            if failures > 0 {
                                j.retry = t + [0, 2, 10, 60][failures as usize];
                            }
                            store.start(&mut j)?;
                        }
                    }
                    continue;
                }
                j.worker = pid;
                j.phase = Phase::NeedsHost;
                j.reader = None;
                j.runtime.birth = None;
                j.runtime.bridge = false;
                j.runtime.unfiltered = false;
                j.fault = Some("observer stopped, recover from authorized host".into());
            } else if j.reader.is_some() && !j.emitted {
                if let Some(x) = j.until {
                    wait = wait.min(x - t)
                }
                if j.worker == pid || j.phase == Phase::Starting {
                    continue;
                }
                j.worker = pid;
            } else {
                if let Some(x) = j.until {
                    wait = wait.min(x - t)
                }
                if j.retry > t {
                    wait = wait.min(j.retry - t);
                    continue;
                }
                let checked = (|| -> Result<bool> {
                    if j.emitted {
                        return Ok(true);
                    }
                    if let Some(reason) = j.source.app().and_then(|a| down.get(&a)) {
                        bail!("{reason}")
                    }
                    j.source
                        .subscribe(&store.home, &j.cursor, &mut ev)
                        .context("index subscription")?;
                    let hit = candidates
                        .check(&store, &mut j)
                        .context("source read or binding")?;
                    j.advance_quiet(&original.cursor)?;
                    if hit && j.delivery.is_some() {
                        j.split_batch()?;
                    }
                    Ok(hit)
                })();
                j.worker = pid;
                match checked {
                    Ok(hit) => {
                        j.fault = None;
                        j.attempts = 0;
                        j.retry = 0;
                        j.phase = if !hit {
                            Phase::Armed
                        } else if j.target == Target::Wait {
                            Phase::Matched
                        } else {
                            dispatch = true;
                            Phase::Dispatching
                        };
                    }
                    Err(e) => {
                        j.cursor = original.cursor.clone();
                        j.generation = original.generation;
                        let code = e
                            .downcast_ref::<std::io::Error>()
                            .and_then(|x| x.raw_os_error());
                        j.fault = Some(format!("{} {:?}", e, code));
                        let backoff = [2, 10, 60, 300, 900];
                        if let Some(delay) = backoff.get(j.attempts) {
                            j.attempts += 1;
                            j.retry = t + delay;
                            wait = wait.min(*delay);
                            j.phase = Phase::Retrying;
                        } else {
                            j.phase = Phase::Failed;
                        }
                    }
                }
            }
            if dispatch {
                if should_defer_dispatch(STOP.load(Ordering::Relaxed), &busy, &j.session) {
                    // Retain the hit even if the file disappears or the source
                    // changes before a slot opens or while the listener is stopping.
                    // The delivery descriptor or host observer will wake us when
                    // the current turn ends or the next listener starts.
                    j.emitted = true;
                    j.phase = Phase::Armed;
                    dispatch = false;
                }
                if dispatch {
                    busy.insert(j.session.clone());
                }
            }
            if j == original {
                continue;
            }
            j.changed = now();
            if j.phase == Phase::Matched {
                matches.push((original, j));
                continue;
            }
            {
                let _guard = store.lock("state.lock")?;
                if store.get(&j.id).ok().as_ref() != Some(&original) {
                    continue;
                }
                store.save(&j)?;
            }
            if matches!(j.phase, Phase::Failed | Phase::Uncertain | Phase::NeedsHost) {
                notify_issue()
            }
            if dispatch && j.reader.is_none() {
                let s = store.clone();
                let key = (j.id.clone(), j.generation);
                let session = j.session.clone();
                let handle = worker::Worker::spawn(session, move || {
                    if deliver(&s, j).is_err() {
                        notify_issue();
                    }
                })?;
                // This worker was created after subscriptions were built.
                // Rebuild now so completion can wake us without a timer.
                workers.insert(key, handle);
                wait = 0;
            }
        }
        store.commit_matches(&matches)?;
        if !STOP.load(Ordering::Relaxed) {
            let mut duration = Duration::from_secs(wait.max(0) as u64);
            if let Some(next) = next_publication {
                duration = duration.min(next.saturating_duration_since(Instant::now()));
            }
            // WAL writes can wake kqueue before the SQLite writer has committed.
            // One trailing read per burst closes the usual visibility race.
            if let Some(deadline) = settle.take()
                && deadline > Instant::now()
                && has_beeper
            {
                duration = duration.min(deadline.saturating_duration_since(Instant::now()));
            }
            let (changed, unlocked) = ev.wait_with_unlock(candidates.timeout(duration))?;
            if let Some(id) = unlocked.and_then(|key| writer_releases.get(&key))
                && let Some(retry) = publication_retries.get_mut(id)
            {
                *retry = (0, Instant::now());
            }
            if changed && has_beeper {
                settle = Some(Instant::now() + Duration::from_millis(100));
            }
        }
    }
    // Wake any parked pre-submission delivery workers immediately, release
    // service-held client leases, then drain active workers/publishers briefly
    // so in-flight turns can finish and drop their Codex app-server cleanly
    // within the 12-second prepare-upgrade window.
    stop_channel.notify();
    leases.clear();
    let drain_until = Instant::now() + Duration::from_secs(10);
    while !workers.is_empty() || !publishers.is_empty() {
        let ev = Events::new()?;
        let mut done_workers = Vec::new();
        for (key, worker) in &workers {
            if !worker.running(&ev)? {
                done_workers.push(key.clone());
            }
        }
        for key in done_workers {
            if let Some(worker) = workers.remove(&key) {
                worker.join();
            }
        }
        let mut done_publishers = Vec::new();
        for (id, worker) in &publishers {
            if !worker.running(&ev)? {
                done_publishers.push(id.clone());
            }
        }
        for id in done_publishers {
            if let Some(worker) = publishers.remove(&id) {
                worker.join();
            }
        }
        if workers.is_empty() && publishers.is_empty() {
            break;
        }
        let remaining = drain_until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        ev.wait(remaining)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn codex_turn_observer_recovers_immediately_from_rollout_replacement() -> Result<()> {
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
            serde_json::json!({
                "type": "event_msg",
                "payload": {"type": "task_complete", "turn_id": Uuid::new_v4().to_string()}
            })
        };
        fs::write(&rollout, format!("{}\n", done()))?;

        let mut codex_turns = HashMap::new();
        let entry = new_codex_turn(&home, &sid).context("initial snapshot")?;
        codex_turns.insert(sid.clone(), entry);

        // Replace the rollout file with a fresh inode (simulating rotation/truncation).
        let replacement = sessions.join(format!("rollout-2026-01-01T00-00-00-{sid}.tmp"));
        fs::write(&replacement, "")?;
        fs::rename(&replacement, &rollout)?;

        // observe_codex_turn must detect the replacement, immediately re-snapshot,
        // and subscribe ev to the NEW inode on the same tick.
        let mut ev = Events::new()?;
        assert!(!observe_codex_turn(&home, &sid, &mut codex_turns, &mut ev));
        assert!(codex_turns.contains_key(&sid));

        let mut file = File::options().append(true).open(&rollout)?;
        writeln!(file, "{}", done())?;
        file.flush()?;
        assert!(
            ev.wait(Duration::from_secs(2))?,
            "ev was not subscribed to replacement rollout inode"
        );
        let mut ev2 = Events::new()?;
        assert!(observe_codex_turn(&home, &sid, &mut codex_turns, &mut ev2));
        Ok(())
    }

    #[test]
    fn stopping_defers_new_dispatches_even_with_free_slots() {
        let mut busy = HashSet::new();
        assert!(!should_defer_dispatch(false, &busy, "s1"));
        assert!(should_defer_dispatch(true, &busy, "s1"));
        busy.insert("s1".to_owned());
        assert!(should_defer_dispatch(false, &busy, "s1"));
        assert!(!should_defer_dispatch(false, &busy, "s2"));
        for s in ["s2", "s3", "s4"] {
            busy.insert(s.to_owned());
        }
        assert!(should_defer_dispatch(false, &busy, "s5"));
    }
}
