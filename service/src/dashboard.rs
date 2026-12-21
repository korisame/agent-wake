//! A bounded, opt-in technical history and a snapshot for the optional menu app.
//! No subscriptions to user data, external clients, prompts, or raw diagnostics.
use super::*;
use agent_wake::turn::{Ending, Harness};
use std::io::Write;

const FILE: &str = "dashboard-history.json";
const LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(super) enum Setting {
    /// Start recording only if no preference exists. Used by the app installer.
    Init,
    /// Record future closures and explicit rearms.
    Enable,
    /// Stop recording without removing earlier rows.
    Pause,
    /// Erase only the optional archive. Does not change the recording preference.
    Clear,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    Finished,
    Stopped,
    Rearmed,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Mail,
    MailSet,
    Beeper,
    BeeperRequests,
    Whatsapp,
    AppAlert,
    TelegramAlert,
    WhatsappAlert,
    OutlookAlert,
    InstagramAlert,
    File,
    LogLine,
    HttpJson,
    Artifact,
    Arrival,
    Process,
    Handoff,
    WebBadge,
    WindowBadge,
    Turn,
    Signal,
    CheckIn,
    CodexUsage,
    AgyUsage,
}

// The only string in the on-disk projection is a validated watch UUID.
// In particular, a case, session, cursor, address, path or signal name is
// not part of this type. Missing outcomes never imply a successful task.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    id: String,
    generation: u32,
    source: Kind,
    target: Target,
    harness: Option<Harness>,
    phase: Phase,
    since: i64,
    until: Option<i64>,
    changed: i64,
    stop_after: Option<u32>,
    skipped: u64,
    ending: Option<Ending>,
    action: Option<Action>,
    at: i64,
}
impl Entry {
    fn project(job: &Job) -> Self {
        let source = match &job.source {
            Source::Beeper { .. } => Kind::Beeper,
            Source::BeeperRequests { .. } => Kind::BeeperRequests,
            Source::Whatsapp { .. } => Kind::Whatsapp,
            Source::AppAlert(rule) => match rule.app.as_str() {
                "org.telegram.desktop" | "ru.keepcoder.telegram" => Kind::TelegramAlert,
                "net.whatsapp.whatsapp" => Kind::WhatsappAlert,
                "com.microsoft.outlook" => Kind::OutlookAlert,
                _ if rule.instagram => Kind::InstagramAlert,
                _ => Kind::AppAlert,
            },
            Source::Mail { .. } => Kind::Mail,
            Source::MailSet(_) => Kind::MailSet,
            Source::File { .. } => Kind::File,
            Source::LogLine(_) => Kind::LogLine,
            Source::HttpJson(_) => Kind::HttpJson,
            Source::Artifact { .. } => Kind::Artifact,
            Source::Arrival(_) => Kind::Arrival,
            Source::Process { .. } => Kind::Process,
            Source::Handoff(_) => Kind::Handoff,
            Source::WebBadge(_) => Kind::WebBadge,
            Source::WindowBadge(_) => Kind::WindowBadge,
            Source::Turn(_) => Kind::Turn,
            Source::Signal { .. } => Kind::Signal,
            Source::CheckIn { .. } => Kind::CheckIn,
            Source::CodexUsage { .. } => Kind::CodexUsage,
            Source::AgyUsage { .. } => Kind::AgyUsage,
        };
        Self {
            id: job.id.clone(),
            generation: job.generation,
            source,
            target: job.target,
            harness: match &job.source {
                Source::Turn(t) => Some(t.harness),
                _ => None,
            },
            phase: job.phase,
            since: job.since,
            until: job.until,
            changed: job.changed,
            stop_after: job.stop_after,
            skipped: job.cursor.quiet.as_ref().map_or(0, |q| q.skipped),
            ending: job.cursor.ending,
            action: None,
            at: job.changed,
        }
    }
    pub(super) fn from_job(job: &Job, action: Action) -> Self {
        Self {
            action: Some(action),
            at: now(),
            ..Self::project(job)
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct History {
    schema: u8,
    enabled: bool,
    entries: Vec<Entry>,
}
impl History {
    fn read(store: &Store) -> Result<Option<Self>> {
        let path = store.root.join(FILE);
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
            Ok(m) => ensure!(m.is_file(), "invalid dashboard archive"),
        }
        let saved = Store::read_json::<Self>(&path)?;
        ensure!(
            saved.schema == 1 && saved.entries.len() <= LIMIT,
            "invalid dashboard archive"
        );
        let mut seen = HashSet::new();
        for row in &saved.entries {
            ensure!(
                row.generation != 0
                    && row.action.is_some()
                    && seen.insert((uuid(&row.id)?, row.generation)),
                "invalid dashboard entry"
            );
        }
        Ok(Some(saved))
    }
    fn save(&self, store: &Store) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(&store.root)?;
        let bytes = serde_json::to_vec(self)?;
        ensure!(bytes.len() <= 262144, "archive too large");
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(store.root.join(FILE))?;
        File::open(&store.root)?.sync_all()?;
        Ok(())
    }
    fn update(store: &Store, setting: Setting) -> Result<()> {
        let prior = Self::read(store)?;
        if prior.is_none() && matches!(setting, Setting::Clear) {
            return Ok(());
        }
        if prior.is_some() && matches!(setting, Setting::Init) {
            return Ok(());
        }
        let mut history = prior.unwrap_or(Self {
            schema: 1,
            enabled: false,
            entries: vec![],
        });
        match setting {
            Setting::Init | Setting::Enable => history.enabled = true,
            Setting::Pause => history.enabled = false,
            Setting::Clear => history.entries.clear(),
        }
        history.save(store)
    }
    fn append(store: &Store, entry: Entry) -> Result<()> {
        let Some(mut history) = Self::read(store)? else {
            return Ok(());
        };
        if !history.enabled {
            return Ok(());
        }
        history
            .entries
            .retain(|e| e.id != entry.id || e.generation != entry.generation);
        history.entries.insert(0, entry);
        history.entries.truncate(LIMIT);
        history.save(store)
    }
}

// Caller holds state.lock and has already committed the primary transition.
// A full disk, damaged archive or interrupted client may omit a row. Never
// replay a delivery or report a committed operation as failed because of it.
pub(super) fn append(store: &Store, entry: Entry) {
    if History::append(store, entry).is_err() {
        eprintln!("Dashboard history unavailable. The watch transition was committed.");
    }
}
pub(super) fn record(store: &Store, job: &Job, action: Action) {
    append(store, Entry::from_job(job, action));
}

#[derive(Deserialize)]
struct Listener {
    pid: u32,
    birth: u64,
    boot: String,
}
fn listener_pid(store: &Store) -> Option<u32> {
    let entry: Listener = Store::read_json(&store.root.join("listener.json")).ok()?;
    (entry.pid > 1
        && entry.boot == recovery::boot().ok()?
        && recovery::birth(entry.pid).ok()? == entry.birth)
        .then_some(entry.pid)
}

fn row(job: &Job, names: bool, pid: Option<u32>) -> Result<serde_json::Value> {
    let mut item = serde_json::to_value(Entry::project(job))?;
    item["can_stop"] = job.pending_only().into();
    if let Source::CheckIn { name } = &job.source {
        item["can_check_in"] = job.can_check_in().into();
        if names {
            item["name"] = name.as_str().into();
        }
    } else if names && let Some(case) = &job.case {
        item["name"] = case.as_str().into();
    }
    // Access is current state only. The history never stores browser details.
    if let Some(access) = job.access_event()
        && matches!(
            job.phase,
            Phase::Armed | Phase::Dispatching | Phase::Matched | Phase::Queued | Phase::Resumed
        )
    {
        item["access"] = serde_json::to_value(access)?;
    }
    let issue = match job.fault.as_deref() {
        Some("Mail Reader authorization needed") => Some("mail_access"),
        Some("Mail Reader needs label support or authorized host") => Some("mail_reader"),
        Some("client closed") => Some("client_closed"),
        Some("session unavailable before delivery") => Some("session"),
        _ if job.phase == Phase::NeedsHost => Some("host"),
        _ if job.stalled_counter() && !matches!(job.phase, Phase::Failed | Phase::Uncertain) => {
            Some("counter_stalled")
        }
        _ if job.phase.active()
            && job
                .cursor
                .badge
                .is_some_and(|b| !b.available && b.access.is_none()) =>
        {
            Some("page")
        }
        _ if job.phase.active()
            && job.phase != Phase::Starting
            && (pid != Some(job.worker)
                || recovery::boot().ok() != Some(job.runtime.boot.as_str())) =>
        {
            Some("listener")
        }
        _ if job.phase.active()
            && job.reader.is_some()
            && !recovery::alive(job, &Events::new()?) =>
        {
            Some("host")
        }
        _ if job.phase.active() && job.runtime.unfiltered => Some("unfiltered"),
        _ => None,
    };
    item["issue"] = issue.into();
    Ok(item)
}

fn snapshot(store: &Store, names: bool) -> Result<serde_json::Value> {
    let (jobs, history, pid, quarantine) = {
        let _guard = store.lock("state.lock")?;
        // Resolve a possible crash between publishing a result and retiring
        // the old state with the same generation precedence as Store::get.
        let mut jobs = HashMap::<String, Job>::new();
        for live in [true, false] {
            for j in store.jobs(live)? {
                if jobs
                    .get(&j.id)
                    .is_none_or(|prev| j.generation >= prev.generation)
                {
                    jobs.insert(j.id.clone(), j);
                }
            }
        }
        (
            jobs,
            History::read(store),
            listener_pid(store),
            fs::read_dir(store.root.join("quarantine"))?.count(),
        )
    };
    let (status, archive) = match history {
        Ok(Some(h)) => (if h.enabled { "enabled" } else { "paused" }, h.entries),
        Ok(None) => ("off", vec![]),
        Err(_) => ("unavailable", vec![]),
    };
    let mut active = Vec::new();
    let mut recent = Vec::new();
    for j in jobs.values() {
        if j.phase.active() {
            active.push(row(j, names, pid)?);
        } else {
            recent.push(row(j, names, pid)?);
        }
    }
    for entry in archive {
        if jobs
            .get(&entry.id)
            .is_none_or(|j| j.generation != entry.generation)
        {
            recent.push(serde_json::to_value(entry)?);
        }
    }
    active.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    recent.sort_by(|a, b| {
        b["at"]
            .as_i64()
            .cmp(&a["at"].as_i64())
            .then_with(|| b["generation"].as_u64().cmp(&a["generation"].as_u64()))
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    Ok(serde_json::json!({
        "schema":1,"version":env!("CARGO_PKG_VERSION"),"history":status,"capacity":LIMIT,
        "listener":pid.is_some(),"listener_pid":pid,"quarantined":quarantine,"active":active,"recent":recent,
    }))
}
pub(super) fn run(store: &Store, names: bool, history: Option<Setting>) -> Result<()> {
    if let Some(setting) = history {
        let _guard = store.lock("state.lock")?;
        History::update(store, setting)?;
        output!("{}", serde_json::json!({"updated":true}));
    } else {
        output!("{}", snapshot(store, names)?);
    }
    Ok(())
}
