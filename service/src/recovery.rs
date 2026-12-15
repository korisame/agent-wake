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
        if selected.is_some_and(|id| id != job.id) {
            continue;
        }
        if handoff && job.phase == Phase::NeedsHost {
            continue;
        }
        if job.phase == Phase::Dispatching || job.until.is_some_and(|t| t <= now()) {
            continue;
        }
        if handoff || job.phase == Phase::NeedsHost || (job.reader.is_some() && !alive(&job, &ev)) {
            replace(store, &job)?;
            count += 1;
        }
    }
    Ok(count)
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
