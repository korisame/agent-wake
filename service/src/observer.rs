//! Only a process already authorized for the chosen resource can observe it.
use super::*;

// A busy application can miss the entire short recovery window. Allow two
// more attempts only while a failed read itself took at least one AX timeout.
// A fast missing-pin failure never qualifies for the longer delays.
pub(super) fn counter_backoff(attempt: usize, elapsed: Duration) -> Option<i64> {
    match attempt {
        0..=3 => Some([2, 6, 20, 60][attempt]),
        4 | 5 if elapsed >= Duration::from_millis(350) => Some([90, 180][attempt - 4]),
        _ => None,
    }
}

// On an opted-in counter, loss of the pin (including a Mac restart)
// must reach the original session. Never follow a replacement PID or
// mislabel a missing browser as a sign-in page or an unread message.
fn signal_lost_source(j: &mut Job) -> bool {
    if matches!(&j.source, Source::WebBadge(rule) if rule.login_origin.is_some())
        && let Some(badge) = &mut j.cursor.badge
    {
        badge.interrupt(agent_wake::web_badge::Access::SourceLost);
        j.emitted = true;
        j.phase = Phase::Armed;
        j.retry = 0;
        j.attempts = 0;
        j.fault = None;
        return true;
    }
    false
}

fn defer_on_stop(store: &Store, id: &str, pid: u32, birth: u64) -> Result<()> {
    let _guard = store.lock("state.lock")?;
    let Ok(mut j) = store.get(id) else {
        return Ok(());
    };
    if j.phase.active()
        && j.phase != Phase::NeedsHost
        && j.reader == Some(pid)
        && j.runtime.boot == recovery::boot()?
        && j.runtime.birth == Some(birth)
    {
        if j.phase == Phase::Dispatching {
            j.emitted = true;
            j.phase = Phase::Armed;
            j.changed = now();
        }
        // Clear this exiting reader's birth token while preserving j.reader so
        // a still-running listener immediately sees !recovery::alive() and
        // respawns a fresh host-events reader instead of re-dispatching to us.
        j.runtime.birth = None;
        j.runtime.bridge = false;
        j.runtime.unfiltered = false;
        store.save(&j)?;
    }
    Ok(())
}

struct StopDefer<'a> {
    store: &'a Store,
    id: &'a str,
    pid: u32,
    birth: u64,
}
impl Drop for StopDefer<'_> {
    fn drop(&mut self) {
        if listener::stopping() {
            let _ = defer_on_stop(self.store, self.id, self.pid, self.birth);
        }
    }
}

pub(super) fn host_events(store: Store, id: String) -> Result<()> {
    listener::install_stop_handler()?;
    let pid = std::process::id();
    let birth = recovery::birth(pid)?;
    // Declare before lease/bridge/pinned/badge so reverse drop order releases
    // client leases and readers first, then runs defer_on_stop even on early ?.
    let _stop_defer = StopDefer {
        store: &store,
        id: &id,
        pid,
        birth,
    };
    let mut candidates = artifact::Candidates::default();
    let mut lease = None;
    let mut bridge: Option<bridge::Peer> = None;
    // Keep progress over frequent usage samples in memory. Persist on a match
    // or after 4 MiB. Restarting replays the gap from the last durable offset.
    let mut progress: Option<(u32, Cursor)> = None;
    let mut settle = false;
    let mut pinned: Option<return_ui::Reader> = None;
    let mut badge: Option<return_ui::badge::Reader> = None;
    loop {
        let mut ev = Events::new()?;
        ev.cancellation(libc::SIGTERM)?;
        ev.cancellation(libc::SIGINT)?;
        let mut j = match store.observed(&id, &mut ev) {
            Ok(job) => job,
            Err(_)
                if !store.path(&id, true).try_exists()?
                    && !store.path(&id, false).try_exists()? =>
            {
                break;
            }
            Err(error) => return Err(error),
        };
        if j.reader != Some(pid)
            || j.runtime.boot != recovery::boot()?
            || j.runtime.birth != Some(birth)
            || j.phase == Phase::NeedsHost
        {
            break;
        }
        if j.phase == Phase::Dispatching {
            bridge = None;
            badge = None;
            pinned = None;
            deliver(&store, j)?;
            if listener::stopping() {
                break;
            }
            continue;
        }
        if listener::stopping() {
            break;
        }
        if !j.phase.active() && j.stop_after == Some(j.generation) {
            break;
        }
        let before = j.clone();
        candidates.begin(std::slice::from_ref(&j));
        let time = now();
        let until = j.until.unwrap_or(time + 86400 * 30);
        if time >= until {
            break;
        }
        // A resumed CLI can ask the original authorized reader to continue.
        // While the event is being evaluated, watch only the control files.
        if j.emitted
            && j.target != Target::Wait
            && (matches!(j.phase, Phase::Starting | Phase::Armed) || j.awaiting_review())
        {
            let remaining = until.min(j.changed + 900) - time;
            if remaining <= 0 {
                if j.awaiting_review() {
                    notify_issue();
                }
                break;
            }
            ev.wait(Duration::from_secs(remaining as u64))?;
            if listener::stopping() {
                break;
            }
            continue;
        }
        if j.emitted || !j.phase.active() {
            break;
        }
        if j.retry > time {
            ev.wait(Duration::from_secs((j.retry.min(until) - time) as u64))?;
            if listener::stopping() {
                break;
            }
            continue;
        }

        let mut delay = until - time;
        if let Source::MailSet(filter) = &j.source
            && let Some(n) = filter.reconcile_seconds
        {
            delay = delay.min(i64::from(n));
        }
        if let Source::HttpJson(rule) = &j.source {
            let wait = rule.remaining_seconds(&j.cursor, time);
            delay = delay.min(if wait > 0 { wait } else { rule.interval as i64 });
        }
        let read_started = Instant::now();
        let observed = (|| -> Result<bool> {
            if let Source::HttpJson(rule) = &j.source {
                if rule.remaining_seconds(&j.cursor, time) > 0 {
                    return Ok(false);
                }
                return rule.check(&mut j.cursor);
            }
            if let Source::Arrival(rule) = &j.source {
                return candidates.arrival(rule, j.generation, &mut j.cursor, &mut ev);
            }
            if let Some(pid) = j.source.counter_pid() {
                let reader = match &mut badge {
                    Some(live) => live,
                    None => badge.insert(return_ui::badge::Reader::start(
                        &j.source,
                        &j.cursor,
                        Duration::from_secs(delay as u64),
                    )?),
                };
                return reader.check(pid, &mut j.cursor, &ev);
            }
            if let Source::Handoff(rule) = &j.source {
                let reader = match &mut pinned {
                    Some(live) => live,
                    None => pinned.insert(return_ui::Reader::start(
                        rule,
                        &j.cursor,
                        Duration::from_secs(delay as u64),
                    )?),
                };
                return reader.check(rule, &j.cursor, &ev);
            }
            if let Some(app) = j.source.app() {
                if lease.is_none() {
                    ensure!(!listener::stopping(), "stopping");
                    lease = Some(app.acquire(&store.home)?);
                    ensure!(!listener::stopping(), "stopping");
                }
                if !lease.as_ref().context("missing client")?.alive(&ev) {
                    // Once the owner exits, don't reopen an app the user closed.
                    j.fault = Some("client closed".into());
                    bail!("client closed");
                }
                if app == App::Mail
                    && (bridge.is_some()
                        || File::open(app.db(&store.home))
                            .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied))
                {
                    if bridge.is_none() {
                        bridge = Some(bridge::Peer::start(&store.home, Some(&j.id))?);
                    }
                    j.runtime.bridge = true;
                    let reader = bridge.as_mut().context("missing bridge")?;
                    j.runtime.unfiltered =
                        !reader.quiet && j.cursor.quiet.as_ref().is_some_and(|v| v.count() > 0);
                    return reader.observe(&ev, &mut j.cursor);
                }
                j.runtime.unfiltered = false;
            }
            j.source.subscribe(&store.home, &j.cursor, &mut ev)?;
            if matches!(
                j.source,
                Source::CodexUsage { .. } | Source::Turn(_) | Source::LogLine(_)
            ) {
                let mut next = progress
                    .take()
                    .filter(|(generation, _)| *generation == j.generation)
                    .map_or_else(|| j.cursor.clone(), |(_, c)| c);
                let hit = j.source.check(&store.home, &mut next, j.since, false)?;
                if hit || next.position.saturating_sub(j.cursor.position) >= 4 * 1024 * 1024 {
                    j.cursor = next;
                } else {
                    progress = Some((j.generation, next));
                }
                return Ok(hit);
            }
            candidates.check(&store, &mut j)
        })()
        .and_then(|hit| {
            j.advance_quiet(&before.cursor)?;
            if hit && j.delivery.is_some() {
                j.split_batch()?;
            }
            Ok(hit)
        });
        match observed {
            Ok(hit) => {
                j.phase = Phase::Armed;
                j.emitted = hit;
                j.attempts = 0;
                j.runtime.failures = 0;
                j.retry = 0;
                j.fault = None;
            }
            Err(_) if listener::stopping() => break,
            Err(_) if j.source.counter_pid().is_some() => {
                // A busy browser can interrupt AX IPC during a window change.
                // Rebind *only* to the saved pin and keep the last stable count.
                // Stop immediately for a changed browser or revoked permission.
                badge = None;
                if let Some(b) = &mut j.cursor.badge {
                    b.available = false;
                }
                let pid = j.source.counter_pid().context("missing counter PID")?;
                let time = now();
                if let Some(backoff) = counter_backoff(j.attempts, read_started.elapsed())
                    && until > time
                    && return_ui::badge::can_recover(pid, &j.cursor)
                {
                    j.phase = Phase::Retrying;
                    j.retry = time + backoff;
                    delay = (until - time).min(backoff);
                    j.attempts += 1;
                    j.fault = Some("reconnecting to pinned counter".into());
                } else if time < until && signal_lost_source(&mut j) {
                    // The ordinary delivery path owns the event and retains
                    // the generation, destination and no-queue policy.
                } else {
                    j.phase = if until <= time {
                        Phase::Expired
                    } else {
                        Phase::NeedsHost
                    };
                    j.reader = None;
                    j.runtime.birth = None;
                    j.fault = Some(
                        if matches!(j.source, Source::WindowBadge(_)) {
                            "counter unavailable, check original app window"
                        } else {
                            "counter unavailable, check original browser and tab"
                        }
                        .into(),
                    );
                }
            }
            Err(_) if matches!(j.source, Source::LogLine(_)) => {
                // Rotations or gaps cannot be repaired by following the new
                // path. Keep a reviewable result and never deliver a match.
                j.phase = if until <= now() {
                    Phase::Expired
                } else {
                    Phase::Failed
                };
                j.reader = None;
                j.runtime.birth = None;
                j.fault = Some("log continuity unavailable, review before a fresh watch".into());
            }
            Err(e) if matches!(j.source, Source::HttpJson(_)) => {
                j.cursor = before.cursor.clone();
                j.generation = before.generation;
                if agent_wake::http_json::is_permanent(&e) {
                    j.phase = if until <= now() {
                        Phase::Expired
                    } else {
                        Phase::Failed
                    };
                    j.reader = None;
                    j.runtime.birth = None;
                    j.fault = Some("http-json configuration or policy rejected".into());
                } else {
                    let backoff = [60, 300, 900, 3600]
                        .get(j.attempts)
                        .copied()
                        .unwrap_or(3600);
                    j.phase = Phase::Retrying;
                    j.fault = Some("http-json transient fetch error".into());
                    j.attempts = j.attempts.saturating_add(1);
                    j.retry = now() + backoff;
                    delay = delay.min(backoff);
                }
            }
            Err(_) if j.needs_original_page() => {
                j.phase = if until <= now() {
                    Phase::Expired
                } else {
                    Phase::Failed
                };
                j.reader = None;
                j.runtime.birth = None;
                j.fault = Some("handoff view unavailable, verify before a fresh watch".into());
            }
            Err(e) => {
                j.cursor = before.cursor.clone();
                j.generation = before.generation;
                bridge = None;
                j.runtime.bridge = false;
                j.runtime.unfiltered = false;
                let closed = j.fault.as_deref() == Some("client closed");
                let denial = e.to_string() == "Mail Reader lacks permission";
                let legacy = e.to_string() == "Mail Reader lacks label support";
                if let Some(&backoff) = [2, 10, 60, 300, 900].get(j.attempts)
                    && !closed
                    && !denial
                    && !legacy
                {
                    j.phase = Phase::Retrying;
                    j.fault = Some("host source".into());
                    j.attempts += 1;
                    j.retry = time + backoff;
                    delay = delay.min(backoff);
                } else {
                    j.phase = Phase::NeedsHost;
                    j.reader = None;
                    j.runtime.birth = None;
                    j.fault = Some(
                        if closed {
                            "client closed"
                        } else if legacy {
                            "Mail Reader needs label support or authorized host"
                        } else if denial {
                            "Mail Reader authorization needed"
                        } else {
                            "recover from authorized host"
                        }
                        .into(),
                    );
                }
            }
        }
        if before != j {
            let _guard = store.lock("state.lock")?;
            if store.get(&id).ok().as_ref() != Some(&before) {
                bridge = None;
                continue;
            }
            j.changed = now();
            store.save(&j)?;
        }
        if matches!(j.phase, Phase::NeedsHost | Phase::Failed | Phase::Expired) {
            if j.phase == Phase::NeedsHost || (j.phase == Phase::Failed && j.target != Target::Wait)
            {
                notify_issue();
            }
            break;
        }
        if listener::stopping() {
            break;
        }
        if j.emitted || before.generation != j.generation {
            badge = None;
            if j.emitted {
                bridge = None;
                pinned = None;
            }
            continue;
        }
        let mut duration = Duration::from_secs(delay as u64);
        // WAL writes can wake kqueue before the commit becomes visible.
        let sqlite = j.source.sqlite();
        if settle && sqlite {
            duration = duration.min(Duration::from_millis(100));
        }
        settle = ev.wait(candidates.timeout(duration))?;
        if listener::stopping() {
            break;
        }
        if settle && sqlite {
            std::thread::sleep(Duration::from_millis(12));
        }
    }
    drop(bridge);
    drop(badge);
    drop(pinned);
    drop(lease);
    Ok(())
}
