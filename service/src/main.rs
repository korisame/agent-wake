// Keep dropped pipes on the ordinary Result path, including lease cleanup.
macro_rules! output {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        writeln!(std::io::stdout().lock(),$($arg)*)?
    }};
}

mod agy;
mod artifact;
mod bridge;
mod client;
mod codex;
mod codex_rpc;
mod deadline;
mod dispatch;
mod health;
mod listener;
mod messages;
mod observer;
mod store;
use store::Store;
mod hermes;
mod mcp;
mod recovery;
mod return_ui;
mod routine;
mod scope;
mod skill_file;
mod skill_routes;
mod skills;
mod worker;
use agent_wake::{events, sources};
use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use client::{ClientAccess, Lease};
use events::Events;
use serde::{Deserialize, Serialize};
use sources::{App, Cursor, Source};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
#[derive(Parser)]
#[command(version, about = "Local event waits for agent sessions")]
struct Cli {
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Inspect pending request chat IDs or wait in the foreground. No saved watch.
    BeeperRequests {
        #[arg(long)]
        account: String,
        /// Also show matching inbound rows after this local message ID.
        #[arg(long, value_parser=clap::value_parser!(i64).range(0..))]
        after: Option<i64>,
        /// Return on a new request message or after this many seconds.
        #[arg(long, default_value_t=0, value_parser=clap::value_parser!(u64).range(0..=86400))]
        wait: u64,
    },
    /// Preview or apply routine Mail templates from reviewed references, scoped to one watch.
    Quiet(routine::Options),
    /// Check a public waiting state and pin strength without registering a watch.
    HandoffCheck(Box<agent_wake::handoff::Handoff>),
    /// Check the counter and tab pin without registering a watch.
    WebBadgeCheck(Box<agent_wake::web_badge::WebBadge>),
    /// Check that a delivered return still holds in the original tab. Never consumes it.
    HandoffVerify {
        id: String,
        #[arg(long)]
        generation: u32,
    },
    /// Plan, apply, verify or remove narrowly scoped guidance in personal skills.
    Skills(skills::Options),
    /// Register a one-shot wait. Use a UNIX timestamp for --until.
    Watch {
        #[arg(long, value_enum)]
        target: Target,
        #[arg(long)]
        session: Option<String>,
        /// Explicit Antigravity CLI model ID from agy models. Credit fallback is disabled.
        #[arg(long)]
        agy_model: Option<String>,
        #[arg(long)]
        until: Option<i64>,
        /// Last local numeric index row already processed.
        #[arg(long)]
        after: Option<i64>,
        /// Deliver one distinct Beeper or Mail message per generation, even in a burst.
        #[arg(long)]
        per_message: bool,
        /// Cap deliveries. Use 1 for a single event or N for N distinct Beeper or Mail messages.
        #[arg(long, value_parser=clap::value_parser!(u32).range(1..))]
        stop_after: Option<u32>,
        /// Private local case reference. Never sent to a model as part of the wake prompt.
        #[arg(long)]
        case: Option<String>,
        #[command(subcommand)]
        source: Source,
    },
    /// Verify service registration, clients, state integrity and active readers.
    Doctor {
        /// Allow a new listener to restore existing watches, using local notifications.
        #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u64).range(0..=300))]
        wait: u64,
    },
    /// Verify the pending skill-only invocation in this exact Codex turn.
    Current,
    /// Check the optional separately consented Mail reader, without exposing messages.
    ReaderCheck,
    /// Reattach pending observers from an authorized host without moving their cursors.
    Recover {
        /// Restore only the chosen watch.
        id: Option<String>,
        #[arg(long, hide = true)]
        handoff: bool,
    },
    #[command(hide = true)]
    PrepareUpgrade {
        #[arg(long)]
        stopped: bool,
    },
    /// Show active waits and their delivery state, without source details.
    List {
        #[arg(long)]
        all: bool,
    },
    /// Read exact source reference and status by ID.
    Show { id: String },
    /// Block for the signal, without querying the message source.
    Await {
        id: String,
        /// Return an error if another handler already rearmed this watch.
        #[arg(long)]
        generation: Option<u32>,
        /// Consume a matched local result when the event itself is the goal. Single consumer only.
        #[arg(long, requires = "generation")]
        finish: bool,
        #[arg(long, default_value_t = 3600)]
        timeout: u64,
    },
    /// Wait for any or all of 2 to 64 existing local watch generations.
    AwaitSet {
        #[command(flatten)]
        group: scope::Group,
        /// Overall wait in seconds. Zero takes one snapshot. Watches stay intact.
        #[arg(long,default_value_t=3600,value_parser=clap::value_parser!(u64).range(0..=604800))]
        timeout: u64,
    },
    /// Expose a fixed set of wait generations through one read-only MCP tool.
    McpSet {
        #[command(flatten)]
        group: scope::Group,
        /// Overall limit per call in seconds. Watches stay intact.
        #[arg(long,default_value_t=45,value_parser=clap::value_parser!(u64).range(1..=86400))]
        timeout: u64,
        /// Print a scoped client configuration to stdout instead of serving.
        #[arg(long, value_enum)]
        config: Option<mcp::Client>,
    },
    /// Expose one generation of a local wait as a read-only MCP tool over stdio.
    Mcp {
        /// Exact ID returned by watch --target wait.
        #[arg(long)]
        id: String,
        #[arg(long,value_parser=clap::value_parser!(u32).range(1..))]
        generation: u32,
        /// Each call ends after this many seconds. The watch remains available.
        #[arg(long,default_value_t=45,value_parser=clap::value_parser!(u64).range(1..=86400))]
        timeout: u64,
        /// Print a scoped client configuration to stdout instead of serving. Writes no settings.
        #[arg(long, value_enum)]
        config: Option<mcp::Client>,
    },
    /// Emit a local completion event, with no arbitrary payload.
    Emit {
        id: String,
        #[arg(long)]
        generation: Option<u32>,
        /// Producer-reported outcome. Check the original result before acting.
        #[arg(long, value_enum, requires = "generation")]
        ending: Option<agent_wake::turn::Ending>,
        /// Record a routine outcome and continue a recurring direct signal without a client turn.
        #[arg(long, requires = "generation", conflicts_with = "ending")]
        routine: bool,
    },
    /// Stop an active wait and discard its source metadata.
    Cancel {
        id: String,
        #[arg(long)]
        generation: Option<u32>,
    },
    /// Stop exactly this generation. Repeating the command reports absence.
    Stop {
        id: String,
        #[arg(long, value_parser=clap::value_parser!(u32).range(1..))]
        generation: u32,
    },
    /// Close a handled event and discard its source metadata.
    Finish {
        id: String,
        #[arg(long)]
        generation: Option<u32>,
    },
    /// Continue from the matched cursor, retaining subsequent arrivals.
    Rearm {
        id: String,
        #[arg(long)]
        generation: Option<u32>,
        /// Acknowledge only the first message of this batch and continue one at a time.
        #[arg(long, requires = "generation")]
        per_message: bool,
    },
    /// Save the local high-water mark before an authorized send.
    Mark {
        #[arg(value_enum)]
        source: App,
    },
    /// Resolve an Apple Mail local message row to technical references.
    MailRef { row: i64 },
    /// List local synced Apple Mail mailbox IDs and URLs.
    Mailboxes,
    #[command(hide = true)]
    Serve,
    #[command(hide = true)]
    HostEvents { id: String },
}
#[derive(Serialize, Deserialize, ValueEnum, Debug, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Target {
    Codex,
    Agy,
    /// Dedicated Hermes oneshot with the ChatGPT subscription and no external tools.
    Hermes,
    Wait,
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Starting,
    Armed,
    Retrying,
    NeedsHost,
    Dispatching,
    Matched,
    Resumed,
    Queued,
    Expired,
    Failed,
    Uncertain,
}
impl Phase {
    fn active(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Armed | Self::Retrying | Self::NeedsHost | Self::Dispatching
        )
    }
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
struct Job {
    id: String,
    session: String,
    target: Target,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agy_model: Option<String>,
    cwd: PathBuf,
    source: Source,
    cursor: Cursor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivery: Option<messages::Queue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stop_after: Option<u32>,
    since: i64,
    until: Option<i64>,
    phase: Phase,
    emitted: bool,
    generation: u32,
    worker: u32,
    changed: i64,
    attempts: usize,
    retry: i64,
    fault: Option<String>,
    reader: Option<u32>,
    #[serde(default)]
    case: Option<String>,
    #[serde(default)]
    runtime: recovery::Runtime,
}
impl Job {
    fn needs_original_page(&self) -> bool {
        matches!(self.source, Source::Handoff(_)) && !self.emitted
    }
    fn verify_return(&self) -> Result<()> {
        let Source::Handoff(rule) = &self.source else {
            bail!("not a handoff")
        };
        ensure!(
            self.emitted
                && matches!(
                    self.phase,
                    Phase::Matched | Phase::Queued | Phase::Resumed | Phase::Dispatching
                )
                && self.until.is_some_and(|v| v > now()),
            "handoff has no current delivered result"
        );
        return_ui::verify(rule, &self.cursor)?;
        ensure!(self.until.is_some_and(|v| v > now()), "handoff expired");
        Ok(())
    }
    fn overlaps(&self, other: &Job) -> bool {
        if let (Source::WebBadge(a), Source::WebBadge(b)) = (&self.source, &other.source) {
            return a.pid == b.pid
                && a.label == b.label
                && a.role == b.role
                && a.origin == b.origin
                && a.path == b.path
                && self.cursor.stamp == other.cursor.stamp;
        }
        if let (Source::Handoff(a), Source::Handoff(b)) = (&self.source, &other.source) {
            // A caller cannot start redundant readers for one human step by
            // changing the timeout, pending label, or selection strategy.
            return a.pid == b.pid && self.cursor == other.cursor;
        }
        self.source == other.source
    }
    fn check_chain(&self, live: &[Job]) -> Result<()> {
        use agent_wake::turn::Harness;
        // A chain of turn watches must never point back to its source.
        type Node<'a> = (Harness, &'a str);
        fn edge(j: &Job) -> Option<(Node<'_>, Node<'_>)> {
            let Source::Turn(t) = &j.source else {
                return None;
            };
            let target = match j.target {
                Target::Codex => Harness::Codex,
                Target::Agy => Harness::Agy,
                Target::Hermes => Harness::Hermes,
                Target::Wait => return None,
            };
            Some(((t.harness, &t.from_session), (target, &j.session)))
        }
        let Some((origin, to)) = edge(self) else {
            return Ok(());
        };
        let mut todo = vec![to];
        let mut seen = HashSet::new();
        while let Some(node) = todo.pop() {
            ensure!(node != origin, "agent wait would create a cycle");
            if seen.insert(node) {
                for job in live.iter().filter(|j| j.id != self.id) {
                    if let Some((from, next)) = edge(job)
                        && from == node
                    {
                        todo.push(next)
                    }
                }
            }
        }
        Ok(())
    }
    fn check_generation(&self, expected: Option<u32>) -> Result<()> {
        ensure!(
            expected.is_none_or(|x| x == self.generation),
            "stale generation, check current state"
        );
        Ok(())
    }
    fn check_identity(&self) -> Result<()> {
        uuid(&self.id)?;
        self.validate_quiet()?;
        if let Source::WebBadge(rule) = &self.source {
            rule.validate()?;
        }
        if let Source::Handoff(rule) = &self.source {
            rule.validate()?;
            ensure!(
                self.stop_after == Some(1)
                    && self.generation == 1
                    && self.delivery.is_none()
                    && self
                        .until
                        .is_some_and(|v| v > self.since && v.saturating_sub(self.since) <= 86_402),
                "handoff needs a single bounded wait"
            );
        }
        if let Some(limit) = self.stop_after {
            ensure!(limit >= self.generation, "invalid delivery limit");
            ensure!(
                if self.source.app().is_some() {
                    self.delivery.is_some()
                } else {
                    limit == 1
                },
                "--stop-after above 1 requires beeper, beeper-requests, mail or mail-set"
            );
        }
        if let Some(q) = &self.delivery {
            q.validate(self)?;
        }
        if let Some(model) = &self.agy_model {
            ensure!(
                self.target == Target::Agy
                    && model.len() <= 96
                    && model
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                    && model
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c)),
                "use --agy-model only with --target agy and an exact model ID"
            );
        }
        match self.target {
            Target::Wait => ensure!(self.session.is_empty(), "local wait cannot name a session"),
            Target::Hermes => {
                hermes::identity(&self.session)?;
                ensure!(
                    self.case.is_none(),
                    "Hermes receives only the trigger. Use --target wait for a private brief"
                );
            }
            _ => {
                uuid(&self.session)?;
            }
        }
        ensure!(
            self.generation > 0 && self.cwd.is_absolute(),
            "invalid job identity"
        );
        if let Some(case) = &self.case {
            ensure!(
                !case.is_empty()
                    && case.len() <= 96
                    && case
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
                "invalid case reference"
            );
        }
        Ok(())
    }
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn uuid(id: &str) -> Result<String> {
    let s = Uuid::parse_str(id)?.to_string();
    ensure!(s == id, "canonical UUID required");
    Ok(s)
}
fn receipt(j: &Job) -> serde_json::Value {
    let mut data = serde_json::json!({"id":j.id,"target":j.target,"session":j.session,"state":j.phase,"generation":j.generation,"until":j.until,"worker":j.worker,"changed":j.changed,"fault":j.fault,"reader":j.reader,"ending":j.cursor.ending});
    if let Some(badge) = j.cursor.badge {
        data["counter_available"] = badge.available.into();
    }
    if let Some(q) = &j.cursor.quiet {
        data["quiet"] = serde_json::json!({"rules":q.count(),"skipped":q.skipped,"cycles":q.cycles,
            "unfiltered":j.runtime.bridge && j.runtime.unfiltered});
    }
    if let Some(limit) = j.stop_after {
        data["stop_after"] = limit.into();
        data["last_generation"] = (limit == j.generation).into();
    }
    data
}
fn summary(j: &Job) -> Result<()> {
    output!("{}", receipt(j));
    Ok(())
}
fn notify_issue() {
    if !std::env::current_exe()
        .ok()
        .zip(std::env::home_dir())
        .is_some_and(|(path, h)| path == h.join(".local/bin/agent-wake"))
    {
        return;
    }
    if let Ok(limit) = deadline::path() {
        let _ = Command::new(limit)
            .args([
                "5", "/usr/bin/osascript", "-e",
                "display notification \"Un’attesa richiede verifica. Controlla agent-wake list --all.\" with title \"Agent Wake\"",
            ])
            .output();
    }
}
// Only this process or the service (never both) may own a dispatch.
fn deliver(s: &Store, mut j: Job) -> Result<()> {
    {
        let _guard = s.lock("state.lock")?;
        if s.get(&j.id).ok().as_ref() != Some(&j) {
            return Ok(());
        }
    }
    use dispatch::Outcome;
    let handoff = matches!(j.source, Source::Handoff(_));
    let stale = handoff && j.verify_return().is_err();
    if handoff {
        // AX IPC can take time. Honor a cancellation during the fresh read.
        let _guard = s.lock("state.lock")?;
        if s.get(&j.id).ok().as_ref() != Some(&j) {
            return Ok(());
        }
    }
    let outcome = if stale {
        Outcome::State(Phase::Failed)
    } else if dispatch::validate(&s.home, &j).is_err() {
        // A missing working directory or unavailable client was detected
        // before any adapter ran. Preserve the exact pending event.
        Outcome::State(Phase::NeedsHost)
    } else {
        dispatch::send(&s.home, &j).unwrap_or(Outcome::State(Phase::Uncertain))
    };
    let phase;
    {
        let _guard = s.lock("state.lock")?;
        if s.get(&j.id).ok().as_ref() != Some(&j) {
            return Ok(());
        }
        phase = match outcome {
            Outcome::Finish => {
                return s.remove(&j.id);
            }
            Outcome::Rearm if j.stop_after == Some(j.generation) => {
                if j.cursor
                    .ending
                    .is_none_or(|v| v == agent_wake::turn::Ending::Completed)
                {
                    return s.remove(&j.id);
                }
                Phase::Resumed
            }
            Outcome::Rearm if matches!(j.source, Source::Process { .. }) => Phase::Resumed,
            Outcome::Rearm if j.until.is_none_or(|t| t > now()) => {
                return s.rearm(&mut j).map(|_| ());
            }
            Outcome::Rearm => Phase::Expired,
            Outcome::State(phase) => phase,
        };
        if stale {
            j.reader = None;
            j.runtime.birth = None;
            j.fault = Some("handoff no longer confirmed before delivery".into());
        } else if phase == Phase::NeedsHost {
            j.emitted = true;
            j.reader = None;
            j.runtime.birth = None;
            j.runtime.bridge = false;
            j.fault = Some("session unavailable before delivery".into());
        }
        j.phase = phase;
        j.changed = now();
        s.save(&j)?;
    }
    if stale || matches!(phase, Phase::Uncertain | Phase::NeedsHost) {
        notify_issue();
    }
    Ok(())
}
fn main() -> Result<()> {
    let args = Cli::parse();
    if let Action::WebBadgeCheck(mut rule) = args.command {
        rule.normalize()?;
        let mut cursor = Source::WebBadge(rule.clone()).snapshot(Path::new("/"), None)?;
        output!("{}", return_ui::badge::preflight(&rule, &mut cursor)?);
        return Ok(());
    }
    if let Action::HandoffCheck(mut rule) = args.command {
        rule.normalize()?;
        let source = Source::Handoff(rule.clone());
        let mut cursor = source.snapshot(Path::new("/"), None)?;
        output!("{}", return_ui::preflight(&rule, &mut cursor)?);
        return Ok(());
    }
    let requested = PathBuf::from(std::env::var_os("HOME").context("HOME missing")?);
    if let Action::Skills(options) = &args.command {
        ensure!(
            requested.is_absolute() && requested.symlink_metadata()?.is_dir(),
            "expected an absolute, unlinked home directory"
        );
        return skills::run(&requested.canonicalize()?, options);
    }
    let home = requested.canonicalize()?;
    if let Action::BeeperRequests {
        account,
        after,
        wait,
    } = args.command
    {
        let report = agent_wake::requests::inspect(
            &home,
            account,
            after,
            Duration::from_secs(wait),
            now() - 2,
        )?;
        output!("{}", serde_json::to_string(&report)?);
        return Ok(());
    }
    let store = Store::new(home.clone())?;
    match args.command {
        Action::Quiet(options) => return routine::edit(&store, options),
        Action::Skills(_)
        | Action::HandoffCheck(_)
        | Action::WebBadgeCheck(_)
        | Action::BeeperRequests { .. } => {
            unreachable!()
        }
        Action::Doctor { wait } => return health::doctor(&store, Duration::from_secs(wait)),
        Action::Mcp {
            id,
            generation,
            timeout,
            config,
        } => {
            return mcp::serve(
                &store,
                scope::Scope::one(id, generation),
                Duration::from_secs(timeout),
                config,
            );
        }
        Action::AwaitSet { group, timeout } => {
            return scope::Scope::group(group)?.wait(&store, Duration::from_secs(timeout));
        }
        Action::McpSet {
            group,
            timeout,
            config,
        } => {
            return mcp::serve(
                &store,
                scope::Scope::group(group)?,
                Duration::from_secs(timeout),
                config,
            );
        }
        Action::Current => output!("{}", serde_json::to_string(&codex::current(&store)?)?),
        Action::ReaderCheck => {
            let peer = bridge::Peer::start(&home, None)?;
            output!(
                "Mail Reader ready (label support: {}, routine support: {})",
                peer.labels,
                peer.quiet
            );
        }
        Action::Recover { handoff, id } => {
            let filter = id.as_deref().map(uuid).transpose()?;
            let count = recovery::attach(&store, handoff, filter.as_deref())?;
            output!("attached {count}");
        }
        Action::PrepareUpgrade { stopped } => {
            let _owner = if stopped {
                let start = Instant::now();
                Some(loop {
                    match store.lock("service.lock") {
                        Ok(lock) => break lock,
                        Err(e) if start.elapsed() > Duration::from_secs(12) => return Err(e),
                        Err(_) => std::thread::sleep(Duration::from_millis(100)),
                    }
                })
            } else {
                None
            };
            let _guard = store.lock("state.lock")?;
            let jobs = store.jobs(true)?;
            ensure!(
                !jobs.iter().any(Job::needs_original_page),
                "finish or stop the live browser handoff before upgrading"
            );
            ensure!(
                jobs.iter().all(|j| j.phase != Phase::Dispatching),
                "delivery in progress"
            );
            output!("{} pending", jobs.len());
        }
        Action::Serve => return listener::serve(store),
        Action::HostEvents { id } => return observer::host_events(store, uuid(&id)?),
        Action::Mailboxes => client::mailboxes(&home)?,
        Action::Mark { source } => {
            let _lease = source.acquire(&home)?;
            let db = sources::read_db(&source.db(&home))?;
            output!("{}", sources::mark(&db, source)?);
        }
        Action::MailRef { row } => client::mail_ref(&home, row)?,
        Action::Watch {
            target,
            session,
            agy_model,
            until,
            after,
            per_message,
            stop_after,
            case,
            mut source,
        } => {
            source.normalize()?;
            let handoff = matches!(source, Source::Handoff(_));
            let automatic_window = handoff && until.is_none();
            let (stop_after, until) = if handoff {
                ensure!(
                    stop_after.is_none_or(|v| v == 1) && !per_message,
                    "handoff is one-shot"
                );
                ensure!(
                    until.is_none_or(|v| v <= now() + 86400),
                    "use a handoff window no longer than one day"
                );
                (Some(1), Some(until.unwrap_or_else(|| now() + 1800)))
            } else {
                (stop_after, until)
            };
            let session = match target {
                Target::Wait => {
                    ensure!(session.is_none(), "--target wait does not take --session");
                    String::new()
                }
                Target::Hermes => session.context("exact Hermes oneshot session ID required")?,
                Target::Codex => uuid(
                    &session
                        .or_else(|| std::env::var("CODEX_THREAD_ID").ok())
                        .context("explicit Codex thread required")?,
                )?,
                Target::Agy => {
                    uuid(&session.context("use the exact Antigravity CLI conversation ID")?)?
                }
            };
            ensure!(
                until.is_none_or(|t| t > now()),
                "deadline must be in the future"
            );
            ensure!(
                after.is_none() || source.app().is_some(),
                "--after requires a message index"
            );
            let per_message = per_message || (stop_after.is_some() && source.app().is_some());
            let mut job = Job {
                id: Uuid::new_v4().to_string(),
                session,
                target,
                agy_model,
                cwd: std::env::current_dir()?,
                source,
                cursor: Cursor::default(),
                delivery: per_message.then(messages::Queue::default),
                stop_after,
                since: if after.is_some() { 0 } else { now() - 2 },
                until,
                phase: Phase::Starting,
                emitted: false,
                generation: 1,
                worker: 0,
                changed: now(),
                attempts: 0,
                retry: 0,
                fault: None,
                reader: None,
                case,
                runtime: recovery::Runtime {
                    boot: recovery::boot()?.into(),
                    ..Default::default()
                },
            };
            job.check_identity()?;
            dispatch::validate(&home, &job)?;
            let _lease = job.source.app().map(|a| a.acquire(&home)).transpose()?;
            job.cursor = job.source.snapshot(&home, after)?;
            if let Some(requests) = &mut job.cursor.requests {
                requests.messages_only = job.delivery.is_some();
            }
            if let Source::Handoff(rule) = &job.source {
                return_ui::preflight(rule, &mut job.cursor)?;
            }
            if let Source::WebBadge(rule) = &job.source {
                return_ui::badge::preflight(rule, &mut job.cursor)?;
            }
            // Use one identity when Beeper exposes both a numeric chat and a Matrix room.
            if let Source::Beeper { chat, .. } = &mut job.source {
                chat.clone_from(&job.cursor.binding);
            }
            {
                let _guard = store.lock("state.lock")?;
                store.repair()?;
                let live = store.jobs(true)?;
                job.check_chain(&live)?;
                if let Some(old) = live.iter().find(|j| j.overlaps(&job)) {
                    if matches!(old.source, Source::Process { .. } | Source::Handoff(_)) {
                        ensure!(
                            old.cursor == job.cursor,
                            "previous process instance still pending"
                        );
                    }
                    ensure!(
                        old.source == job.source
                            && old.session == job.session
                            && old.target == job.target
                            && old.delivery.is_some() == per_message
                            && old.stop_after == stop_after
                            && old.agy_model == job.agy_model
                            && (old.until == until
                                || automatic_window && old.until.is_some_and(|v| v > now()))
                            && old.case == job.case,
                        "equivalent active source already registered as {}",
                        old.id
                    );
                    job = old.clone();
                } else {
                    ensure!(live.len() < 64, "watch limit reached");
                    store.start(&mut job)?;
                }
            }
            store.verify_arm(&job.id)?;
        }
        Action::HandoffVerify { id, generation } => {
            let j = {
                let _guard = store.lock("state.lock")?;
                store.get(&id)?
            };
            j.check_generation(Some(generation))?;
            j.verify_return()?;
            let _guard = store.lock("state.lock")?;
            let current = store.get(&id)?;
            ensure!(
                current.generation == generation
                    && current.source == j.source
                    && current.cursor == j.cursor
                    && current.emitted
                    && matches!(
                        current.phase,
                        Phase::Matched | Phase::Queued | Phase::Resumed | Phase::Dispatching
                    ),
                "handoff changed before confirmation"
            );
            output!(
                "{}",
                serde_json::json!({"id":id,"generation":generation,"ok":true,"state":"ready"})
            );
        }
        Action::Show { id } => {
            let _guard = store.lock("state.lock")?;
            output!("{}", serde_json::to_string(&store.get(&id)?)?);
        }
        Action::List { all } => {
            let _guard = store.lock("state.lock")?;
            for j in store.jobs(true)? {
                summary(&j)?
            }
            if all {
                for j in store.jobs(false)? {
                    summary(&j)?
                }
            }
        }
        Action::Await {
            id,
            timeout,
            generation,
            finish,
        } => {
            if finish {
                let _guard = store.lock("state.lock")?;
                let j = store.get(&id)?;
                j.check_generation(generation)?;
                ensure!(j.target == Target::Wait, "--finish requires --target wait");
                ensure!(
                    j.stop_after.is_none_or(|n| n == j.generation),
                    "delivery limit not reached"
                );
            }
            let j = store.wait(&id, timeout, false, generation)?;
            if finish {
                if matches!(j.source, Source::Handoff(_)) {
                    j.verify_return()?;
                }
                ensure!(
                    j.source.same_artifact(&j.cursor)?,
                    "artifact changed, result retained for review"
                );
                let _guard = store.lock("state.lock")?;
                ensure!(
                    store.get(&id)? == j,
                    "result changed before acknowledgement"
                );
                ensure!(
                    j.phase == Phase::Matched
                        && j.target == Target::Wait
                        && j.cursor
                            .ending
                            .is_none_or(|end| end == agent_wake::turn::Ending::Completed),
                    "unconfirmed result retained for review"
                );
                store.remove(&id)?;
                let mut out = receipt(&j);
                out["finished"] = true.into();
                output!("{}", out);
                return Ok(());
            }
            summary(&j)?;
            ensure!(
                matches!(j.phase, Phase::Matched | Phase::Queued | Phase::Resumed),
                "no confirmed match"
            );
        }
        Action::Emit {
            id,
            generation,
            ending,
            routine,
        } => {
            let _guard = store.lock("state.lock")?;
            let mut j = store.get(&id)?;
            j.check_generation(generation)?;
            ensure!(j.until.is_none_or(|t| t > now()), "expired signal");
            ensure!(matches!(j.source, Source::Signal { .. }), "not a signal");
            ensure!(
                j.cursor.quiet.is_none() || generation.is_some(),
                "include --generation after a routine signal"
            );
            if routine {
                j.routine_signal()?;
                store.save(&j)?;
            } else if j.emitted {
                ensure!(j.cursor.ending == ending, "conflicting signal outcome");
            } else {
                ensure!(j.phase.active(), "inactive watch");
                j.emitted = true;
                j.cursor.ending = ending;
                j.changed = now();
                if j.target == Target::Wait {
                    // This local signal is itself the entire observation.
                    // Commit the result before returning to the producer,
                    // even if the listener is temporarily stopped.
                    j.phase = Phase::Matched;
                    j.worker = 0;
                }
                store.save(&j)?;
            }
            summary(&j)?;
        }
        Action::Stop { id, generation } => {
            let _guard = store.lock("state.lock")?;
            uuid(&id)?;
            let state =
                if store.path(&id, true).try_exists()? || store.path(&id, false).try_exists()? {
                    store.close(&id, Some(generation))?;
                    "stopped"
                } else {
                    "absent"
                };
            output!(
                "{}",
                serde_json::json!({"id":id,"generation":generation,"state":state})
            );
        }
        Action::Cancel { id, generation } | Action::Finish { id, generation } => {
            let _guard = store.lock("state.lock")?;
            store.close(&id, generation)?;
            output!("removed {id}");
        }
        Action::Rearm {
            id,
            generation,
            per_message,
        } => {
            {
                let _guard = store.lock("state.lock")?;
                let mut j = store.get(&id)?;
                j.check_generation(generation)?;
                ensure!(
                    (j.stop_after.is_none() && j.cursor.quiet.is_none()) || generation.is_some(),
                    "bounded or filtered watches require --generation"
                );
                if per_message {
                    ensure!(j.cursor.quiet.is_none(), "use a separate counting watch");
                    j.split_batch()?;
                }
                if let store::Rearm::Finished = store.rearm(&mut j)? {
                    output!(
                        "{}",
                        serde_json::json!({"id":id,"generation":j.generation,"state":"finished","stop_after":j.stop_after})
                    );
                    return Ok(());
                }
            }
            store.verify_arm(&id)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
