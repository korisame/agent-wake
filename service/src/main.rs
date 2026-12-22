// Keep dropped pipes on the ordinary Result path, including lease cleanup.
macro_rules! output {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        writeln!(std::io::stdout().lock(),$($arg)*)?
    }};
}

mod agy;
mod agy_app;
mod agy_usage;
mod artifact;
mod bridge;
mod client;
mod codex;
mod codex_rpc;
mod dashboard;
mod deadline;
mod dispatch;
mod duration;
mod evolution;
mod health;
mod listen;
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
mod turn_hook;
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
    /// Read or set how Codex receives new events on this Mac, including existing watches.
    CodexDelivery {
        #[arg(value_enum)]
        mode: Option<codex::Delivery>,
    },
    /// Manage the local evolution preference (`ask`, `auto`, or `off`) and deduplicated gap keys.
    Evolution {
        #[command(subcommand)]
        action: Option<evolution::Command>,
    },
    /// Inspect local results. Acknowledge only an exact, reviewed report.
    CodexResults {
        /// Offer the oldest deferred answer to its own open Codex turn.
        #[arg(long, conflicts_with_all = ["session", "acknowledge"])]
        receive: bool,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        acknowledge: Option<String>,
    },
    /// Wait once in this terminal. For signal, check-in and agy-usage use watch.
    Listen(listen::Options),
    /// Receive or configure one session's native Gemini CLI or Copilot CLI stop hook.
    TurnHook(turn_hook::Options),
    /// Validate the existing Hermes profile and billing evidence without starting a turn.
    HermesCheck {
        #[arg(long)]
        session: String,
        #[command(flatten)]
        hermes: hermes::Options,
    },
    /// Inspect the registration and retained delivery counts for one app, without opening it.
    AlertCheck(agent_wake::alerts::Alert),
    /// Foreground only. Query the signed-in agy CLI once and after each selected turn.
    AgyFollow(agy_usage::Follow),
    /// Read agy usage --json on stdin. List supported buckets or submit a generation-bound sample.
    AgySample {
        #[arg(requires = "generation")]
        id: Option<String>,
        #[arg(long, requires = "id")]
        generation: Option<u32>,
    },
    /// Summarize local waits without opening any message source or agent.
    Dashboard {
        /// Include local case or check-in labels for current records only. Never saved in history.
        #[arg(long)]
        names: bool,
        /// Manage the optional local archive. Does not change any watch.
        #[arg(long, value_enum, conflicts_with = "names")]
        history: Option<dashboard::Setting>,
    },
    /// Inspect pending request chat IDs or wait in the foreground. No saved watch.
    BeeperRequests {
        #[arg(long)]
        account: String,
        /// Also show matching inbound rows after this local message ID.
        #[arg(long, value_parser=clap::value_parser!(i64).range(0..))]
        after: Option<i64>,
        /// Wait for a new message for up to one day. Use seconds or 15m, 1h, 1d.
        #[arg(long, default_value_t=0, value_parser=duration::seconds::<0, 86400>)]
        wait: u64,
        /// Return too when this session queues a Beeper reply on this account. Repeat for more chats.
        #[arg(long, value_name = "ID@GEN")]
        yield_to_reply: Vec<scope::Member>,
    },
    /// Preview or apply routine Mail templates from reviewed references, scoped to one watch.
    Quiet(routine::Options),
    /// Check a public waiting state and pin strength without registering a watch.
    HandoffCheck(Box<agent_wake::handoff::Handoff>),
    /// Check the counter and tab pin without registering a watch.
    WebBadgeCheck(Box<agent_wake::web_badge::WebBadge>),
    /// Preview a replacement tab for a blocked Codex web counter. Never follows an unconfirmed page.
    RebindWeb {
        id: String,
        #[arg(long)]
        generation: u32,
        /// Fingerprint from a reviewed preview of this generation, page and count.
        #[arg(long)]
        confirm: Option<String>,
    },
    /// Check that a delivered return still holds in the original tab. Never consumes it.
    HandoffVerify {
        id: String,
        #[arg(long)]
        generation: u32,
    },
    /// Plan, apply, verify or remove narrowly scoped guidance in personal skills.
    Skills(skills::Options),
    /// Register a wait with an optional --for duration or --until timestamp.
    Watch {
        #[arg(long, value_enum)]
        target: Target,
        #[arg(long)]
        session: Option<String>,
        /// Wait for an occupied Codex thread instead of submitting a queued skill.
        #[arg(long)]
        codex_idle_only: bool,
        /// Explicit Antigravity CLI model ID from agy models. Credit fallback is disabled.
        #[arg(long)]
        agy_model: Option<String>,
        #[command(flatten)]
        hermes: hermes::Options,
        /// Absolute deadline as a Unix timestamp in seconds.
        #[arg(long)]
        until: Option<i64>,
        /// Duration from initial registration, such as 30m, 2h or 7d. Rearming keeps the first deadline.
        #[arg(long="for", value_name="DURATION", conflicts_with="until", value_parser=duration::seconds::<1, {i64::MAX as u64}>)]
        lifetime: Option<u64>,
        /// Last local numeric index row already processed.
        #[arg(long)]
        after: Option<i64>,
        /// Deliver one distinct indexed message per generation, even in a burst.
        #[arg(long)]
        per_message: bool,
        /// Cap deliveries. Use N for indexed messages, arrivals, log lines, turns or signals.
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
        /// Check listener readiness separately. Keep old unhandled and failed counts in the report.
        #[arg(long)]
        service_only: bool,
        /// Allow a new listener to restore existing watches, using local notifications.
        #[arg(long,default_value_t=0,value_parser=duration::seconds::<0, 300>)]
        wait: u64,
    },
    /// Verify the current Codex skill selection, temporary worker binding, or Antigravity App wake.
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
    /// Ask a single pending check-in to recheck its task. Gives no approval or result.
    CheckIn {
        id: String,
        #[arg(long, value_parser=clap::value_parser!(u32).range(1..))]
        generation: u32,
    },
    /// Resolve an unchanged, matched arrival to a local path. Outputs private JSON.
    ArrivalPath {
        id: String,
        #[arg(long, value_parser=clap::value_parser!(u32).range(1..))]
        generation: u32,
    },
    /// Block for the signal, without querying the message source.
    Await {
        id: String,
        /// Return an error if another handler already rearmed this watch.
        #[arg(long)]
        generation: Option<u32>,
        /// Consume a matched local result when the event itself is the goal. Single consumer only.
        #[arg(long, requires = "generation")]
        finish: bool,
        /// Time to wait here, in seconds or 15m, 2h, 1d. Capped at seven days.
        #[arg(long, default_value_t=3600, value_parser=duration::seconds::<0, {u64::MAX}>)]
        timeout: u64,
    },
    /// Wait for any or all of 2 to 64 existing local watch generations.
    AwaitSet {
        #[command(flatten)]
        group: scope::Group,
        /// Overall wait, e.g. 60, 15m or 2h, up to 7d. Zero takes one snapshot. Watches stay intact.
        #[arg(long,default_value_t=3600,value_parser=duration::seconds::<0, 604800>)]
        timeout: u64,
    },
    /// Expose a fixed set of wait generations through one read-only MCP tool.
    McpSet {
        #[command(flatten)]
        group: scope::Group,
        /// Overall limit per call, e.g. 45s or 2m, up to 1d. Watches stay intact.
        #[arg(long,default_value_t=45,value_parser=duration::seconds::<1, 86400>)]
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
        /// Limit per call, e.g. 45s or 2m, up to 1d. The watch remains available.
        #[arg(long,default_value_t=45,value_parser=duration::seconds::<1, 86400>)]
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
        /// Report a shell exit status. Zero maps to completed, all other codes to failed.
        #[arg(long, requires = "generation", conflicts_with_all = ["ending", "routine"])]
        exit_code: Option<u8>,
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
        /// Refuse to discard a result or interrupt a dispatch, even in this generation.
        #[arg(long)]
        pending_only: bool,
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
        /// Wait for a free Codex thread for future deliveries on this watch.
        #[arg(long, requires = "generation")]
        codex_idle_only: bool,
        /// Set a rotating web title's idle limit for future generations. Zero disables it.
        #[arg(long, requires = "generation", conflicts_with = "per_message")]
        title_idle_seconds: Option<u16>,
        /// Last verified web count after review. May only lower the saved baseline.
        #[arg(long, requires = "generation", conflicts_with = "per_message")]
        reviewed_count: Option<u32>,
    },
    /// Save the local high-water mark before an authorized send.
    Mark {
        #[arg(value_enum)]
        source: Index,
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
#[derive(ValueEnum, Clone, Copy)]
enum Index {
    Beeper,
    Mail,
    Whatsapp,
}
#[derive(Serialize, Deserialize, ValueEnum, Debug, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Target {
    Codex,
    Agy,
    /// Antigravity Desktop App conversation woken via the local language_server hub.
    AgyApp,
    /// Dedicated Hermes oneshot pinned to its provider and profile.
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    codex_idle_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agy_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hermes: Option<hermes::Binding>,
    cwd: PathBuf,
    source: Source,
    cursor: Cursor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivery: Option<messages::Queue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stop_after: Option<u32>,
    since: i64,
    until: Option<i64>,
    // Only for idempotent registration. The stored deadline always wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lifetime: Option<u64>,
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
    // Called under the generation lock. The first new sample may already
    // include an arrival that replaced an item read while handling the event.
    fn apply_reviewed_count(&mut self, count: u32) -> Result<()> {
        ensure!(
            matches!(self.source, Source::WebBadge(_)),
            "--reviewed-count requires a web counter"
        );
        let badge = self.cursor.badge.as_mut().context("missing counter")?;
        ensure!(
            badge.access.is_none() || badge.available,
            "cannot review a missing inbox"
        );
        ensure!(
            badge.count.is_some_and(|last| count <= last),
            "reviewed count exceeds the saved count, check for new arrivals"
        );
        badge.count = Some(count);
        Ok(())
    }

    // A frozen title is a request to check the source, never a new message.
    fn stalled_counter(&self) -> bool {
        self.cursor.badge.is_some_and(|reading| reading.stalled)
    }
    fn access_event(&self) -> Option<agent_wake::web_badge::Access> {
        self.cursor.badge.and_then(|reading| reading.access)
    }
    fn interrupted_counter(&self) -> bool {
        self.cursor
            .badge
            .is_some_and(|reading| reading.interrupted())
    }

    fn can_check_in(&self) -> bool {
        matches!(self.source, Source::CheckIn { .. })
            && self.phase == Phase::Armed
            && !self.emitted
            && self.until.is_some_and(|end| end > now())
    }

    fn pending_only(&self) -> bool {
        !self.emitted
            && matches!(
                self.phase,
                Phase::Starting | Phase::Armed | Phase::Retrying | Phase::NeedsHost
            )
    }

    fn awaiting_review(&self) -> bool {
        matches!(self.phase, Phase::Queued | Phase::Resumed)
            || (matches!(self.target, Target::Codex | Target::AgyApp)
                && self.phase == Phase::Matched)
    }

    fn mark_emitted(&mut self, ending: Option<agent_wake::turn::Ending>) -> Result<()> {
        ensure!(self.phase.active(), "inactive watch");
        self.emitted = true;
        self.cursor.ending = ending;
        self.changed = now();
        if self.target == Target::Wait {
            // A local event is the entire observation. Commit before replying
            // to its producer even when the listener is temporarily stopped.
            self.phase = Phase::Matched;
            self.worker = 0;
        }
        Ok(())
    }
    fn needs_original_page(&self) -> bool {
        matches!(self.source, Source::Handoff(_)) && !self.emitted
    }
    fn in_app_browser(&self) -> bool {
        matches!(&self.source, Source::Handoff(rule) if rule.codex_iab)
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
        if let (Source::Arrival(a), Source::Arrival(b)) = (&self.source, &other.source) {
            return a.same_selector(b);
        }
        if let (Source::AppAlert(a), Source::AppAlert(b)) = (&self.source, &other.source) {
            return a.app == b.app;
        }
        if let (Source::WebBadge(a), Source::WebBadge(b)) = (&self.source, &other.source) {
            return a.pid == b.pid
                && a.label == b.label
                && a.role == b.role
                && a.origin == b.origin
                && a.path == b.path
                && (self.cursor.stamp == other.cursor.stamp
                    || ((a.login_origin.is_some() || b.login_origin.is_some())
                        && self
                            .cursor
                            .stamp
                            .split_once('.')
                            .is_some_and(|(window, _)| {
                                other
                                    .cursor
                                    .stamp
                                    .split_once('.')
                                    .is_some_and(|(w, _)| w == window)
                            })));
        }
        if let (Source::Handoff(a), Source::Handoff(b)) = (&self.source, &other.source) {
            // A caller cannot start redundant readers for one human step by
            // changing the timeout, pending label, or selection strategy.
            return a.pid == b.pid && self.cursor == other.cursor;
        }
        self.source == other.source
    }
    // A matching selector alone cannot prove this is the same subscription.
    // Check only the immutable binding. A changing count, a newly registered
    // app or a file still settling must not reset the original baseline.
    fn same_instance(&self, requested: &Job) -> bool {
        let (old, new) = (&self.cursor, &requested.cursor);
        match self.source {
            Source::Process { .. } | Source::Handoff(_) => old == new,
            Source::Arrival(_) | Source::LogLine(_) | Source::HttpJson(_) => {
                old.binding == new.binding
            }
            Source::AppAlert(_) => {
                old.stamp == new.stamp && (old.binding == "0" || old.binding == new.binding)
            }
            Source::WindowBadge(_) | Source::WebBadge(_) => {
                old.binding == new.binding && old.position == new.position && old.stamp == new.stamp
            }
            _ => true,
        }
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
                Target::AgyApp => Harness::AgyApp,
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
        ensure!(
            !self.codex_idle_only || self.target == Target::Codex,
            "--codex-idle-only requires --target codex"
        );
        if let Some(span) = self.lifetime {
            ensure!(
                span > 0
                    && self
                        .until
                        .is_some_and(|end| u64::try_from(end).is_ok_and(|t| t > span)),
                "invalid relative deadline"
            );
        }
        if let Some(pin) = &self.hermes {
            ensure!(
                self.target == Target::Hermes,
                "wrong target for Hermes binding"
            );
            pin.validate()?;
        }
        self.validate_quiet()?;
        if let Source::Arrival(rule) = &self.source {
            rule.validate()?;
        }
        if let Source::LogLine(rule) = &self.source {
            rule.validate()?;
        }
        if let Source::HttpJson(rule) = &self.source {
            rule.validate()?;
        }
        if let Source::WebBadge(rule) = &self.source {
            rule.validate()?;
        }
        if let Some(badge) = self.cursor.badge {
            use agent_wake::web_badge::Access;
            ensure!(
                badge.count.is_some()
                    || matches!(
                        badge.access,
                        Some(Access::WaitingForInbox | Access::SourceLost)
                    ),
                "missing counter baseline"
            );
            if let Some(access) = badge.access {
                ensure!(
                    matches!(&self.source, Source::WebBadge(r) if r.login_origin.is_some())
                        && !badge.stalled
                        && badge.previous.is_none()
                        && badge.available == (access == Access::InboxReturned),
                    "invalid inbox access state"
                );
            }
        }
        if let Source::WindowBadge(rule) = &self.source {
            rule.validate()?;
        }
        if let Source::Handoff(rule) = &self.source {
            rule.validate()?;
            ensure!(
                !rule.codex_iab
                    || self.target == Target::Wait
                    || (self.target == Target::Codex && self.codex_idle_only),
                "in-app browser needs the original Codex turn or a local waiter"
            );
        }
        if let Source::CheckIn { name } = &self.source {
            ensure!(
                sources::valid_check_in(name) && self.cursor.ending.is_none(),
                "invalid check-in"
            );
        }
        if matches!(self.source, Source::Handoff(_) | Source::CheckIn { .. }) {
            ensure!(
                self.stop_after == Some(1)
                    && self.generation == 1
                    && self.delivery.is_none()
                    && self
                        .until
                        .is_some_and(|v| v > self.since && v.saturating_sub(self.since) <= 86_402),
                "manual step needs a single bounded wait"
            );
        }
        if let Some(limit) = self.stop_after {
            ensure!(limit >= self.generation, "invalid delivery limit");
            ensure!(
                if self.source.messages() {
                    self.delivery.is_some()
                } else if matches!(
                    self.source,
                    Source::Arrival(_)
                        | Source::LogLine(_)
                        | Source::HttpJson(_)
                        | Source::Turn(_)
                        | Source::Signal { .. }
                ) {
                    true
                } else {
                    limit == 1
                },
                "--stop-after above 1 requires arrival, log-line, http-json, turn, signal, whatsapp, beeper, beeper-requests, mail or mail-set"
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
    if j.codex_idle_only {
        data["codex_idle_only"] = true.into();
    }
    if j.in_app_browser() {
        data["pin"] = "codex-iab".into();
    }
    if let Some(badge) = j.cursor.badge {
        data["counter_available"] = badge.available.into();
        if let Some(access) = badge.access {
            data["access"] = serde_json::json!(access);
        }
        if badge.stalled {
            data["counter_stalled"] = true.into();
        }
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
    notify(
        "display notification \"Un’attesa richiede verifica. Controlla agent-wake list --all.\" with title \"Agent Wake\"",
    );
}
fn notify_report() {
    notify(
        "display notification \"Risultato disponibile sul Mac. Apri Terminale ed esegui agent-wake codex-results.\" with title \"Agent Wake\"",
    );
}
fn notify(script: &str) {
    if !std::env::current_exe()
        .ok()
        .zip(std::env::home_dir())
        .is_some_and(|(path, h)| path == h.join(".local/bin/agent-wake"))
    {
        return;
    }
    if let Ok(limit) = deadline::path() {
        let _ = Command::new(limit)
            .args(["5", "/usr/bin/osascript", "-e", script])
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
    let stale = !listener::stopping() && handoff && j.verify_return().is_err();
    if !listener::stopping() && handoff {
        // AX IPC can take time. Honor a cancellation during the fresh read.
        let _guard = s.lock("state.lock")?;
        if s.get(&j.id).ok().as_ref() != Some(&j) {
            return Ok(());
        }
    }
    let outcome = if listener::stopping() {
        Outcome::Defer
    } else if stale {
        Outcome::State(Phase::Failed)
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
            Outcome::Defer => {
                // Graceful listener or observer stop before any bytes crossed
                // the adapter pipe. Keep the matched event armed for the next
                // listener, and mark an exiting host-events reader departed so
                // a live listener never re-dispatches to it during teardown.
                j.emitted = true;
                j.phase = Phase::Armed;
                if j.reader == Some(std::process::id()) {
                    j.runtime.birth = None;
                    j.runtime.bridge = false;
                    j.runtime.unfiltered = false;
                }
                j.changed = now();
                s.save(&j)?;
                return Ok(());
            }
            Outcome::Finish => {
                return s.retire(&j, dashboard::Action::Finished);
            }
            Outcome::Rearm if j.stop_after == Some(j.generation) => {
                if j.cursor
                    .ending
                    .is_none_or(|v| v == agent_wake::turn::Ending::Completed)
                {
                    return s.retire(&j, dashboard::Action::Finished);
                }
                Phase::Resumed
            }
            Outcome::Rearm if matches!(j.source, Source::Process { .. }) => Phase::Resumed,
            Outcome::Rearm if j.until.is_none_or(|t| t > now()) => {
                return s.rearm(&mut j).map(|_| ());
            }
            Outcome::Rearm => Phase::Expired,
            Outcome::CodexQueued(id) => {
                j.runtime.codex_submission = Some(id);
                Phase::Queued
            }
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
            j.runtime.unfiltered = false;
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
    if let Action::TurnHook(options) = args.command {
        return turn_hook::run(&home, options);
    }
    if let Action::HermesCheck { session, hermes } = args.command {
        return hermes.check(&home, &session);
    }
    if let Action::Listen(options) = args.command {
        let code = listen::run(&home, options)?;
        if code != 0 {
            // All leases and file handles have been released by run.
            std::process::exit(code);
        }
        return Ok(());
    }
    if let Action::AlertCheck(mut alert) = args.command {
        alert.normalize()?;
        output!("{}", alert.inspect(&home)?);
        return Ok(());
    }
    if let Action::BeeperRequests {
        account,
        after,
        wait,
        yield_to_reply,
    } = args.command
    {
        let duration = Duration::from_secs(wait);
        let since = now() - 2;
        let report = if yield_to_reply.is_empty() {
            agent_wake::requests::inspect(&home, account, after, duration, since)?
        } else {
            ensure!(wait > 0, "--yield-to-reply requires a positive --wait");
            let store = Store::new(home.clone())?;
            let check = scope::queued_replies(&store, &account, yield_to_reply)?;
            agent_wake::requests::inspect_with_replies(
                &home, &account, after, duration, since, check,
            )?
        };
        output!("{}", serde_json::to_string(&report)?);
        return Ok(());
    }
    let store = Store::new(home.clone())?;
    match args.command {
        Action::CodexResults {
            receive,
            session,
            acknowledge,
        } => {
            if receive {
                let session = std::env::var("CODEX_THREAD_ID").context("Codex session required")?;
                output!("{}", codex::receive_report(&store, &session)?);
                return Ok(());
            }
            return codex::read_reports(&store, session, acknowledge);
        }
        Action::CodexDelivery { mode } => {
            output!(
                "{}",
                serde_json::to_string(&codex::delivery(&store, mode)?)?
            );
        }
        Action::Evolution { action } => return evolution::run(&store, action),
        Action::AgyFollow(options) => return agy_usage::follow(&store, options),
        Action::AgySample { id, generation } => return agy_usage::run(&store, id, generation),
        Action::Dashboard { names, history } => return dashboard::run(&store, names, history),
        Action::Quiet(options) => return routine::edit(&store, options),
        Action::Skills(_)
        | Action::TurnHook(_)
        | Action::HermesCheck { .. }
        | Action::Listen(_)
        | Action::AlertCheck(_)
        | Action::HandoffCheck(_)
        | Action::WebBadgeCheck(_)
        | Action::BeeperRequests { .. } => {
            unreachable!()
        }
        Action::Doctor { wait, service_only } => {
            return health::doctor(&store, Duration::from_secs(wait), service_only);
        }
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
        Action::Current => {
            let job = if std::env::var_os("CODEX_THREAD_ID").is_some() {
                codex::current(&store)?
            } else if std::env::var_os("ANTIGRAVITY_CONVERSATION_ID").is_some() {
                agy_app::current(&store)?
            } else {
                bail!("Codex or Antigravity App session required")
            };
            output!("{}", serde_json::to_string(&job)?);
        }
        Action::ReaderCheck => {
            let peer = bridge::Peer::start(&home, None)?;
            output!(
                "Mail Reader ready (label support: {}, routine support: {})",
                peer.labels,
                peer.quiet
            );
        }
        Action::RebindWeb {
            id,
            generation,
            confirm,
        } => {
            recovery::rebind_web(&store, &uuid(&id)?, generation, confirm.as_deref())?;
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
            ensure!(!codex::publishing(&store)?, "publication in progress");
            output!("{} pending", jobs.len());
        }
        Action::Serve => return listener::serve(store),
        Action::HostEvents { id } => return observer::host_events(store, uuid(&id)?),
        Action::Mailboxes => client::mailboxes(&home)?,
        Action::Mark {
            source: Index::Whatsapp,
        } => {
            output!("{}", agent_wake::whatsapp::mark(&home)?);
        }
        Action::Mark { source } => {
            let source = match source {
                Index::Beeper => App::Beeper,
                Index::Mail => App::Mail,
                Index::Whatsapp => unreachable!(),
            };
            let _lease = source.acquire(&home)?;
            let db = sources::read_db(&source.db(&home))?;
            output!("{}", sources::mark(&db, source)?);
        }
        Action::MailRef { row } => client::mail_ref(&home, row)?,
        Action::Watch {
            target,
            session,
            codex_idle_only,
            agy_model,
            hermes,
            until,
            lifetime,
            after,
            per_message,
            stop_after,
            case,
            mut source,
        } => {
            source.normalize()?;
            let until = match lifetime {
                Some(span) => Some(duration::deadline(now(), span)?),
                None => until,
            };
            let manual = matches!(source, Source::Handoff(_) | Source::CheckIn { .. });
            let automatic_window = manual && until.is_none();
            let (stop_after, until) = if manual {
                ensure!(
                    stop_after.is_none_or(|v| v == 1) && !per_message,
                    "manual step is one-shot"
                );
                ensure!(
                    until.is_none_or(|v| v <= now() + 86400),
                    "use a manual step window no longer than one day"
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
                Target::AgyApp => uuid(
                    &session
                        .or_else(|| std::env::var("ANTIGRAVITY_CONVERSATION_ID").ok())
                        .context("explicit Antigravity App conversation required")?,
                )?,
            };
            ensure!(
                until.is_none_or(|t| t > now()),
                "deadline must be in the future"
            );
            ensure!(
                after.is_none() || source.messages(),
                "--after requires a message index"
            );
            let per_message = per_message || (stop_after.is_some() && source.messages());
            let cwd = std::env::current_dir()?;
            let hermes = hermes.bind(&home, &cwd, &session, target)?;
            let mut job = Job {
                id: Uuid::new_v4().to_string(),
                session,
                target,
                codex_idle_only,
                agy_model,
                hermes,
                cwd,
                source,
                cursor: Cursor::default(),
                delivery: per_message.then(messages::Queue::default),
                stop_after,
                since: if after.is_some() { 0 } else { now() - 2 },
                until,
                lifetime,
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
            if job.in_app_browser() && target == Target::Codex {
                ensure!(
                    std::env::var("CODEX_THREAD_ID").as_deref() == Ok(job.session.as_str()),
                    "arm the in-app browser from its original Codex thread"
                );
                ensure!(
                    codex::delivery(&store, None)? != codex::Delivery::Local,
                    "local delivery keeps the original thread untouched, use --target wait"
                );
                job.codex_idle_only = true;
            }
            job.check_identity()?;
            dispatch::validate(&home, &job)?;
            let _lease = job.source.app().map(|a| a.acquire(&home)).transpose()?;
            job.cursor = listen::bind(&mut job.source, &home, after, job.delivery.is_some())?;
            if job.delivery.is_some() {
                job.cursor.poll_position = None;
            }
            {
                let _guard = store.lock("state.lock")?;
                store.repair()?;
                let live = store.jobs(true)?;
                job.check_chain(&live)?;
                if let Some(old) = live.iter().find(|j| j.overlaps(&job)) {
                    ensure!(
                        old.same_instance(&job),
                        "source instance changed, review pending watch {}",
                        old.id
                    );
                    ensure!(
                        old.source == job.source
                            && old.session == job.session
                            && old.target == job.target
                            && old.codex_idle_only == job.codex_idle_only
                            && old.delivery.is_some() == per_message
                            && old.stop_after == stop_after
                            && old.agy_model == job.agy_model
                            && old.hermes == job.hermes
                            && (if let Some(span) = lifetime {
                                old.lifetime == Some(span) && old.until.is_some_and(|v| v > now())
                            } else {
                                old.until == until
                                    || automatic_window && old.until.is_some_and(|v| v > now())
                            })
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
        Action::ArrivalPath { id, generation } => {
            let job = {
                let _guard = store.lock("state.lock")?;
                store.get(&id)?
            };
            job.check_generation(Some(generation))?;
            let Source::Arrival(rule) = &job.source else {
                bail!("expected an arrival watch")
            };
            ensure!(
                job.emitted
                    && matches!(
                        job.phase,
                        Phase::Matched | Phase::Queued | Phase::Resumed | Phase::Dispatching
                    ),
                "no confirmed arrival"
            );
            // Directory reads never hold the shared lock.
            let path = rule.resolve(&job.cursor)?;
            let _guard = store.lock("state.lock")?;
            ensure!(store.get(&id)? == job, "result changed during lookup");
            output!("{}", serde_json::json!({"path":path}));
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
            let j = codex::wait(&store, &id, timeout, generation)?;
            if j.stalled_counter() {
                summary(&j)?;
                bail!("rotating counter stalled, result retained for review")
            }
            if j.interrupted_counter() {
                summary(&j)?;
                bail!("inbox access interrupted, result retained for review")
            }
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
                store.retire(&j, dashboard::Action::Finished)?;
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
        Action::CheckIn { id, generation } => {
            let _guard = store.lock("state.lock")?;
            let mut job = store.get(&id)?;
            job.check_generation(Some(generation))?;
            ensure!(
                matches!(job.source, Source::CheckIn { .. }),
                "only a dedicated check-in can receive a manual return"
            );
            // A stale confirmation can neither trigger a different source
            // nor mark a task successful. A duplicate has no side effects.
            let recorded = !job.emitted;
            if recorded {
                ensure!(job.can_check_in(), "check-in no longer waiting");
                job.mark_emitted(None)?;
                store.save(&job)?;
            }
            output!(
                "{}",
                serde_json::json!({"id":job.id,"generation":generation,"recorded":recorded})
            );
        }
        Action::Emit {
            id,
            generation,
            ending,
            exit_code,
            routine,
        } => {
            // No command line or raw status is recorded. A shell status alone
            // cannot distinguish a signal from an explicit nonzero exit.
            let ending = ending.or_else(|| {
                exit_code.map(|code| match code {
                    0 => agent_wake::turn::Ending::Completed,
                    _ => agent_wake::turn::Ending::Failed,
                })
            });
            let _guard = store.lock("state.lock")?;
            let mut j = store.get(&id)?;
            j.check_generation(generation)?;
            ensure!(j.until.is_none_or(|t| t > now()), "expired signal");
            ensure!(matches!(j.source, Source::Signal { .. }), "not a signal");
            ensure!(
                (j.cursor.quiet.is_none() && j.stop_after.is_none_or(|n| n == 1))
                    || generation.is_some(),
                "include --generation for counted or filtered signals"
            );
            if routine {
                j.routine_signal()?;
                store.save(&j)?;
            } else if j.emitted {
                ensure!(j.cursor.ending == ending, "conflicting signal outcome");
            } else {
                j.mark_emitted(ending)?;
                store.save(&j)?;
            }
            summary(&j)?;
        }
        Action::Stop {
            id,
            generation,
            pending_only,
        } => {
            let _guard = store.lock("state.lock")?;
            uuid(&id)?;
            let mut prior = None;
            let state =
                if store.path(&id, true).try_exists()? || store.path(&id, false).try_exists()? {
                    if pending_only {
                        // An event can arrive while the user reads a confirmation
                        // sheet. Recheck both conditions under the commit lock.
                        let job = store.get(&id)?;
                        job.check_generation(Some(generation))?;
                        ensure!(
                            job.pending_only(),
                            "watch has a result or delivery in progress"
                        );
                        store.retire(&job, dashboard::Action::Stopped)?;
                    } else {
                        prior = store.close(&id, Some(generation), dashboard::Action::Stopped)?;
                    }
                    "stopped"
                } else {
                    "absent"
                };
            drop(_guard);
            if let Some(job) = prior {
                codex::acknowledge(&store, &job, Some(generation));
            }
            output!(
                "{}",
                serde_json::json!({"id":id,"generation":generation,"state":state})
            );
        }
        Action::Cancel { id, generation } => {
            let _guard = store.lock("state.lock")?;
            let prior = store.close(&id, generation, dashboard::Action::Stopped)?;
            drop(_guard);
            if let Some(job) = prior {
                codex::acknowledge(&store, &job, generation);
            }
            output!("removed {id}");
        }
        Action::Finish { id, generation } => {
            let _guard = store.lock("state.lock")?;
            let prior = store.close(&id, generation, dashboard::Action::Finished)?;
            drop(_guard);
            if let Some(job) = prior {
                codex::acknowledge(&store, &job, generation);
            }
            output!("removed {id}");
        }
        Action::Rearm {
            id,
            generation,
            per_message,
            codex_idle_only,
            title_idle_seconds,
            reviewed_count,
        } => {
            {
                let _guard = store.lock("state.lock")?;
                let mut j = store.get(&id)?;
                j.check_generation(generation)?;
                ensure!(
                    (j.stop_after.is_none()
                        && j.cursor.quiet.is_none()
                        && j.access_event().is_none())
                        || generation.is_some(),
                    "bounded or filtered watches require --generation"
                );
                if codex_idle_only {
                    ensure!(
                        j.target == Target::Codex
                            && std::env::var("CODEX_THREAD_ID").ok().as_deref() == Some(&j.session),
                        "change delivery from the original Codex session"
                    );
                    j.codex_idle_only = true;
                }
                if per_message {
                    ensure!(j.cursor.quiet.is_none(), "use a separate counting watch");
                    j.split_batch()?;
                }
                if let Some(seconds) = title_idle_seconds {
                    let Source::WebBadge(rule) = &mut j.source else {
                        bail!("--title-idle-seconds requires a web counter")
                    };
                    rule.title_idle_seconds = (seconds != 0).then_some(seconds);
                    rule.validate()?;
                }
                if let Some(count) = reviewed_count {
                    j.apply_reviewed_count(count)?;
                }
                let prior = (j.phase == Phase::Queued).then(|| j.clone());
                let result = store.rearm(&mut j)?;
                drop(_guard);
                if let Some(job) = prior {
                    codex::acknowledge(&store, &job, generation);
                }
                if let store::Rearm::Finished = result {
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
pub(crate) fn with_sigusr1_noop<R>(f: impl FnOnce() -> R) -> R {
    use std::sync::Mutex;
    static LOCK: Mutex<()> = Mutex::new(());
    extern "C" fn noop(_: i32) {}

    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut prev = std::mem::MaybeUninit::<libc::sigaction>::uninit();
    let mut action = unsafe { std::mem::zeroed::<libc::sigaction>() };
    action.sa_sigaction = noop as *const () as usize;
    action.sa_flags = 0;
    // SAFETY: valid signal and valid sigaction structs while holding LOCK.
    assert_eq!(
        unsafe { libc::sigaction(libc::SIGUSR1, &action, prev.as_mut_ptr()) },
        0
    );
    struct Restore(libc::sigaction);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: restoring previous SIGUSR1 disposition while holding LOCK.
            unsafe {
                libc::sigaction(libc::SIGUSR1, &self.0, std::ptr::null_mut());
            }
        }
    }
    let _restore = Restore(unsafe { prev.assume_init() });
    f()
}

#[cfg(test)]
mod tests;
