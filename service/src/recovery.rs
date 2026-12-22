//! A PID alone can name an unrelated process after reboot, or even within one login.
use super::*;
pub(crate) use agent_wake::process::{birth, boot};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub(crate) struct Runtime {
    pub boot: String,
    pub birth: Option<u64>,
    pub restored: u32,
    pub failures: u8,
    pub bridge: bool,
    pub unfiltered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codex_submission: Option<String>,
}
pub fn alive(j: &Job, events: &Events) -> bool {
    let (Some(pid), Some(start)) = (j.reader, j.runtime.birth) else {
        return false;
    };
    boot().is_ok_and(|session| j.runtime.boot == session)
        && events.process(pid as usize).is_ok()
        && birth(pid).ok() == Some(start)
}
pub fn reset(j: &mut Job, boot: &str) {
    j.worker = 0;
    j.reader = None;
    j.phase = if j.emitted {
        Phase::Armed
    } else {
        Phase::Starting
    };
    j.retry = 0;
    j.attempts = 0;
    j.fault = None;
    j.runtime = Runtime {
        boot: boot.into(),
        restored: j.runtime.restored.saturating_add(1),
        ..Default::default()
    };
    j.changed = now();
}
// Call while holding state.lock. Never take a new source snapshot in recovery.
pub fn replace(store: &Store, job: &Job) -> Result<()> {
    ensure!(
        !job.needs_original_page(),
        "handoff requires a fresh explicit pin"
    );
    ensure!(
        job.phase.active()
            && job.phase != Phase::Dispatching
            && !job.until.is_some_and(|t| t <= now()),
        "inactive watch"
    );
    let mut next = job.clone();
    reset(&mut next, boot()?);
    store.start(&mut next)
}
// An older dedicated reader can deliver mail without supporting its rules.
// Only an explicit, scoped recovery can transfer a healthy reader. Validate
// the authorized host outside state.lock, discarding all tentative progress.
fn transfer_mail(store: &Store, id: &str) -> Result<bool> {
    uuid(id)?;
    let before = {
        let _guard = store.lock("state.lock")?;
        if !store.path(id, true).try_exists()? {
            return Ok(false);
        }
        store.get(id)?
    };
    if !before.runtime.bridge
        || before.phase != Phase::Armed
        || before.emitted
        || before.source.app() != Some(App::Mail)
        || before.until.is_some_and(|t| t <= now())
    {
        return Ok(false);
    }
    let mut preview = before.cursor.clone();
    before
        .source
        .check(&store.home, &mut preview, before.since, false)
        .context("verify this account from an authorized Mail host")?;
    let _guard = store.lock("state.lock")?;
    ensure!(
        store.get(id)? == before,
        "watch changed during recovery, check current state"
    );
    replace(store, &before)?;
    Ok(true)
}
fn should_attach(job: &Job, handoff: bool, selected: Option<&str>, reader_alive: bool) -> bool {
    if selected.is_some_and(|id| id != job.id) {
        return false;
    }
    if handoff && job.phase == Phase::NeedsHost {
        return false;
    }
    if job.phase == Phase::Dispatching || job.until.is_some_and(|t| t <= now()) {
        return false;
    }
    handoff
        || job.phase == Phase::NeedsHost
        || (job.phase == Phase::Retrying
            && (selected.is_some() || job.source.counter_pid().is_none()))
        || (job.reader.is_some() && !reader_alive)
}

pub fn attach(store: &Store, handoff: bool, selected: Option<&str>) -> Result<usize> {
    if !handoff
        && let Some(id) = selected
        && transfer_mail(store, id)?
    {
        return Ok(1);
    }
    let _owner = if handoff {
        ensure!(store.root.join(".maintenance").is_dir(), "installer only");
        Some(store.lock("service.lock")?)
    } else {
        None
    };
    let _guard = store.lock("state.lock")?;
    let ev = Events::new()?;
    let mut count = 0;
    for job in store.jobs(true)? {
        if should_attach(&job, handoff, selected, alive(&job, &ev)) {
            replace(store, &job)?;
            count += 1;
        }
    }
    Ok(count)
}
// A user can close the tab while the browser remains open. A normal
// recover must never pick a replacement. This explicit path requires two
// stable reads in the same process and a reviewed, generation-bound receipt.
fn blocked_web(job: &Job, generation: u32, session: Option<&str>) -> Result<()> {
    job.check_generation(Some(generation))?;
    ensure!(
        matches!(job.target, Target::Codex | Target::AgyApp)
            && session == Some(job.session.as_str()),
        "use the original session"
    );
    ensure!(
        job.phase == Phase::NeedsHost
            && !job.emitted
            && job.reader.is_none()
            && !job.until.is_some_and(|end| end <= now())
            && matches!(&job.source, Source::WebBadge(rule) if rule.unique_window)
            && job.cursor.badge.is_some_and(|b| !b.available && !b.stalled),
        "expected a blocked unique-window web counter without a pending delivery"
    );
    Ok(())
}

fn reviewed_tab(job: &Job, candidate: &Cursor) -> Result<(String, Job)> {
    use sha2::{Digest, Sha256};
    ensure!(
        candidate.position == job.cursor.position && candidate.binding == job.cursor.binding,
        "browser instance changed"
    );
    ensure!(
        !candidate.stamp.is_empty() && candidate.stamp != job.cursor.stamp,
        "original pin present, use recover"
    );
    let count = candidate
        .badge
        .filter(|b| b.available && !b.stalled)
        .and_then(|b| b.count)
        .context("replacement counter unavailable")?;
    let digest = hex::encode(Sha256::digest(serde_json::to_vec(&(
        "agent-wake/rebind/v1",
        job,
        &candidate.stamp,
        count,
    ))?));
    let mut next = job.clone();
    next.cursor.stamp.clone_from(&candidate.stamp);
    // Never absorb a rise during the gap. A lower, reviewed count catches
    // a replacement arrival that races the new reader's first observation.
    let badge = next.cursor.badge.as_mut().context("missing counter")?;
    badge.count = badge.count.map(|old| old.min(count));
    Ok((digest, next))
}

pub(super) fn rebind_web(
    store: &Store,
    id: &str,
    generation: u32,
    confirm: Option<&str>,
) -> Result<()> {
    let before = {
        let _guard = store.lock("state.lock")?;
        store.get(id)?
    };
    let session = match before.target {
        Target::Codex => std::env::var("CODEX_THREAD_ID").ok(),
        Target::AgyApp => std::env::var("ANTIGRAVITY_CONVERSATION_ID").ok(),
        _ => None,
    };
    blocked_web(&before, generation, session.as_deref())?;
    let Source::WebBadge(rule) = &before.source else {
        bail!("expected web counter")
    };
    ensure!(
        return_ui::badge::can_recover(rule.pid, &before.cursor),
        "original browser process or host access unavailable"
    );
    // Use only the persisted selectors. No AX calls while state.lock is held.
    let mut candidate = before.source.snapshot(&store.home, None)?;
    return_ui::badge::preflight(rule, &mut candidate)?;
    let (digest, next) = reviewed_tab(&before, &candidate)?;
    {
        let _guard = store.lock("state.lock")?;
        ensure!(
            !store.root.join(".maintenance").try_exists()?
                && store.get(id)? == before
                && !before.until.is_some_and(|end| end <= now()),
            "watch changed, review again"
        );
        ensure!(
            !store
                .jobs(true)?
                .iter()
                .any(|j| j.id != id && next.overlaps(j)),
            "another watch already uses this counter"
        );
        let Some(expected) = confirm else {
            drop(_guard);
            output!(
                "{}",
                serde_json::json!({
                    "id":id, "generation":generation, "state":"preview", "confirm":digest,
                    "count":candidate.badge.context("missing counter")?.count,
                    "baseline":next.cursor.badge.context("missing counter")?.count
                })
            );
            return Ok(());
        };
        ensure!(
            digest == expected,
            "replacement or count changed, review again"
        );
        replace(store, &next)?;
    }
    store.verify_arm(id)
}

pub fn note_start(store: &Store) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(&store.root)?;
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() };
    let id = std::process::id();
    let boot = boot()?;
    // A live upgrade deliberately skips blocked readers. The new listener
    // owns their deadlines even while they wait for the authorized host.
    // Under state.lock, change only the owner, preserving the failure, time,
    // generation and cursor. Never restart a reader or repeat an alert here.
    for mut job in store.jobs(true)? {
        if job.phase == Phase::NeedsHost && job.worker != id && job.runtime.boot == boot {
            job.worker = id;
            store.save(&job)?;
        }
    }
    let data = serde_json::json!({"boot":boot,"pid":id,"started":now(),"birth":birth(id)?,"parent":parent,"version":env!("CARGO_PKG_VERSION")});
    serde_json::to_writer(&mut tmp, &data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(store.root.join("listener.json"))?;
    File::open(&store.root)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod web_rebind_tests {
    use super::*;
    use crate::tests::inbox_counter;
    use agent_wake::web_badge::Reading;

    fn blocked(dir: &Path) -> Result<Job> {
        let mut job = inbox_counter(dir)?;
        job.target = Target::Codex;
        job.session = Uuid::new_v4().to_string();
        job.phase = Phase::NeedsHost;
        job.cursor.position = 73;
        job.cursor.binding = "same boot".into();
        job.cursor.stamp = "old tab".into();
        job.cursor.badge.as_mut().unwrap().observe(None);
        Ok(job)
    }

    #[test]
    fn only_the_original_pending_codex_counter_can_change_tabs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let job = blocked(dir.path())?;
        let session = Some(job.session.as_str());
        let check = |x: &Job| blocked_web(x, job.generation, session);
        check(&job)?;
        assert!(blocked_web(&job, job.generation, None).is_err());
        assert!(blocked_web(&job, job.generation, Some("other")).is_err());
        assert!(blocked_web(&job, job.generation + 1, session).is_err());
        let reject = |edit: fn(&mut Job)| {
            let mut other = job.clone();
            edit(&mut other);
            assert!(check(&other).is_err());
        };
        reject(|j| j.phase = Phase::Armed);
        reject(|j| j.phase = Phase::Matched);
        reject(|j| j.target = Target::Wait);
        reject(|j| j.reader = Some(4));
        reject(|j| j.emitted = true);
        reject(|j| j.until = Some(now()));
        reject(|j| {
            j.source = Source::Signal {
                name: "test".into(),
            }
        });
        reject(|j| {
            if let Source::WebBadge(r) = &mut j.source {
                r.unique_window = false
            }
        });
        reject(|j| j.cursor.badge = Some(Reading::initial(3)));
        reject(|j| j.cursor.badge.as_mut().unwrap().mark_stalled());
        Ok(())
    }

    #[test]
    fn review_is_bound_to_the_original_job_exact_candidate_and_count() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let job = blocked(dir.path())?;
        let mut page = job.cursor.clone();
        page.stamp = "new tab".into();
        page.badge = Some(Reading::initial(3));
        let (digest, next) = reviewed_tab(&job, &page)?;
        let mut expected = job.clone();
        expected.cursor.stamp.clone_from(&page.stamp);
        assert_eq!(next, expected);
        assert_eq!(reviewed_tab(&job, &page)?.0, digest);
        let mut other = job.clone();
        other.generation += 1;
        assert_ne!(reviewed_tab(&other, &page)?.0, digest);
        assert_ne!(reviewed_tab(&blocked(dir.path())?, &page)?.0, digest);
        let mut replaced = page.clone();
        replaced.stamp = "another tab".into();
        assert_ne!(reviewed_tab(&job, &replaced)?.0, digest);
        let reject = |edit: fn(&mut Cursor)| {
            let mut changed = page.clone();
            edit(&mut changed);
            assert!(reviewed_tab(&job, &changed).is_err());
        };
        reject(|v| v.position += 1);
        reject(|v| v.binding.clear());
        reject(|v| v.stamp.clear());
        reject(|v| v.stamp = "old tab".into());
        reject(|v| v.badge = None);
        reject(|v| {
            v.badge.as_mut().unwrap().observe(None);
        });
        reject(|v| v.badge.as_mut().unwrap().mark_stalled());
        for (n, old, arrival) in [(4, 3, 4), (2, 2, 3)] {
            page.badge = Some(Reading::initial(n));
            let (hash, resumed) = reviewed_tab(&job, &page)?;
            assert_ne!(hash, digest);
            let mut reading = resumed.cursor.badge.unwrap();
            assert_eq!(reading.count, Some(old));
            assert!(!reading.available);
            assert!(reading.observe(Some(arrival)));
            assert_eq!(reading.previous, Some(old));
        }
        assert_eq!(job.cursor.badge.unwrap().count, Some(3));
        Ok(())
    }

    #[test]
    fn attach_predicate_covers_retrying_without_stealing_pinned_counters() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut wa = crate::tests::local_signal(dir.path(), "wa");
        wa.source = Source::Whatsapp {
            chat_key: "a".repeat(64),
        };
        wa.phase = Phase::Retrying;
        wa.fault = Some("host source".into());
        assert!(should_attach(&wa, false, None, true));

        let mut badge = inbox_counter(dir.path())?;
        badge.phase = Phase::Retrying;
        assert!(!should_attach(&badge, false, None, true));
        assert!(should_attach(&badge, false, Some(&badge.id), true));

        let mut armed = wa.clone();
        armed.phase = Phase::Armed;
        assert!(!should_attach(&armed, false, None, true));

        let mut needs_host = wa.clone();
        needs_host.phase = Phase::NeedsHost;
        assert!(should_attach(&needs_host, false, None, true));
        assert!(!should_attach(&needs_host, true, None, true));

        let mut dispatching = wa.clone();
        dispatching.phase = Phase::Dispatching;
        assert!(!should_attach(&dispatching, false, None, true));

        let mut expired = wa.clone();
        expired.until = Some(now() - 1);
        assert!(!should_attach(&expired, false, None, true));
        Ok(())
    }

    #[test]
    fn attach_replaces_live_retrying_watch_preserving_cursor_and_generation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::new(dir.path().to_owned())?;
        let mut job = crate::tests::local_signal(&store.home, "retrying-signal");
        job.target = Target::Wait;
        job.phase = Phase::Retrying;
        job.fault = Some("host source".into());
        job.attempts = 5;
        job.retry = now() + 600;
        job.generation = 4;
        job.cursor.position = 25044;
        let pid = std::process::id();
        job.reader = Some(pid);
        job.runtime.boot = boot()?.to_owned();
        job.runtime.birth = Some(birth(pid)?);
        let prev_restored = job.runtime.restored;
        store.save(&job)?;

        let count = attach(&store, false, None)?;
        assert_eq!(count, 1);

        let updated = store.get(&job.id)?;
        assert_eq!(updated.phase, Phase::Starting);
        assert_eq!(updated.fault, None);
        assert_eq!(updated.attempts, 0);
        assert_eq!(updated.retry, 0);
        assert_eq!(updated.generation, 4);
        assert_eq!(updated.cursor.position, 25044);
        assert_eq!(updated.runtime.restored, prev_restored + 1);
        Ok(())
    }
}
