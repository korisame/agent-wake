//! A single foreground wait. No Store, watcher files, agent session or daemon.
//! Subscribe before the first check so a producer can act on --ready safely.
use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicI32, Ordering};

const INTERRUPTS: [i32; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];
static INTERRUPT: AtomicI32 = AtomicI32::new(0);
extern "C" fn interrupt(signal: i32) {
    INTERRUPT.store(signal, Ordering::Relaxed);
}
pub(crate) fn interrupted() -> bool {
    INTERRUPT.load(Ordering::Relaxed) != 0
}

#[derive(clap::Args)]
pub(super) struct Options {
    /// Limit in seconds or 15m, 2h, 1d. Zero checks access and the baseline only.
    #[arg(long, default_value_t=300, value_parser=duration::seconds::<0, 86400>)]
    timeout: u64,
    /// Print a separate JSON line once subscribed, for a coordinated producer.
    #[arg(long)]
    ready: bool,
    /// Stop without a match if the direct parent with this PID exits.
    #[arg(long, value_parser=clap::value_parser!(u32).range(2..=2147483647))]
    parent_pid: Option<u32>,
    /// Include the matched filename in local JSON. For arrival only.
    #[arg(long)]
    include_path: bool,
    /// Start at a previously captured message mark.
    #[arg(long, value_parser=clap::value_parser!(i64).range(0..))]
    after: Option<i64>,
    #[command(subcommand)]
    source: Source,
}

/// Canonicalize the private source exactly once for either type of wait.
pub(super) fn bind(
    source: &mut Source,
    home: &Path,
    after: Option<i64>,
    per_message: bool,
) -> Result<Cursor> {
    let mut cursor = source.snapshot(home, after)?;
    match source {
        // Discard the submitted phone number after binding.
        Source::Whatsapp { chat_key } => chat_key.clone_from(&cursor.stamp),
        // Canonical room for both a numeric chat and a Matrix room.
        Source::Beeper { chat, .. } => chat.clone_from(&cursor.binding),
        Source::Handoff(rule) => {
            return_ui::preflight(rule, &mut cursor)?;
        }
        Source::WebBadge(rule) => {
            return_ui::badge::preflight(rule, &mut cursor)?;
        }
        Source::WindowBadge(rule) => return_ui::window::preflight(rule, &mut cursor)?,
        _ => {}
    }
    if let Some(requests) = &mut cursor.requests {
        requests.messages_only = per_message;
    }
    Ok(cursor)
}

fn report(source: &Source, state: &str, cursor: &Cursor, include_path: bool) -> Result<()> {
    let mut status = json!({"source":source.kind(),"state":state});
    if let Some(badge) = &cursor.badge {
        status["available"] = json!(badge.available);
        if let Some(access) = badge.access {
            status["access"] = json!(access);
        }
        if badge.available {
            status["count"] = json!(badge.count);
        }
    }
    if state == "matched" {
        if include_path && let Source::Arrival(rule) = source {
            status["path"] = json!(rule.resolve(cursor)?);
        }
        if let Some(ending) = &cursor.ending {
            status["ending"] = json!(ending);
        }
        if !cursor.matches.is_empty() {
            status["matches"] = json!(cursor.matches.len());
        }
    }
    output!("{}", status);
    Ok(())
}

pub(super) fn run(home: &Path, options: Options) -> Result<i32> {
    // The foreground command runs once per process. Leave the handler in
    // place until after the reader and any client lease have been dropped.
    for n in INTERRUPTS {
        // SAFETY: valid signal number and C handler performing one atomic store.
        let previous = unsafe { libc::signal(n, interrupt as *const () as libc::sighandler_t) };
        ensure!(
            previous != libc::SIG_ERR,
            "cannot install cancellation handler"
        );
    }
    let outcome = wait(home, options);
    let signal = INTERRUPT.load(Ordering::Relaxed);
    if signal != 0 {
        return Ok(128 + signal);
    }
    Ok(if outcome? { 0 } else { 124 })
}

// getppid changes when a process is reparented. A caller must pass its own
// PID so an early exit cannot accidentally turn launchd into the owner.
fn parent_alive(parent: Option<u32>) -> Result<()> {
    if let Some(pid) = parent {
        // SAFETY: getppid has no preconditions.
        ensure!(
            unsafe { libc::getppid() } as u32 == pid,
            "caller exited or wrong parent"
        );
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum CheckOutcome {
    Interrupted,
    Matched,
    Timeout,
    Continue,
}

fn check_outcome(interrupted: bool, matched: bool, expired: bool) -> CheckOutcome {
    if interrupted {
        CheckOutcome::Interrupted
    } else if matched {
        CheckOutcome::Matched
    } else if expired {
        CheckOutcome::Timeout
    } else {
        CheckOutcome::Continue
    }
}

fn wait(home: &Path, options: Options) -> Result<bool> {
    let Options {
        timeout,
        parent_pid,
        mut source,
        after,
        mut ready,
        include_path,
    } = options;
    parent_alive(parent_pid)?;
    if let Some(pid) = parent_pid {
        agent_wake::process::birth(pid)?;
    }
    ensure!(
        !include_path || matches!(source, Source::Arrival(_)),
        "--include-path requires arrival"
    );
    ensure!(
        !matches!(
            source,
            Source::Signal { .. } | Source::CheckIn { .. } | Source::AgyUsage { .. }
        ),
        "this source requires a registered watch"
    );
    ensure!(
        after.is_none() || source.messages(),
        "--after requires a message index"
    );
    source.normalize()?;
    let since = if after.is_some() { 0 } else { now() - 2 };
    let lease = source.app().map(|a| a.acquire(home)).transpose()?;
    let mut cursor = bind(&mut source, home, after, false)?;
    parent_alive(parent_pid)?;
    if interrupted() {
        return Ok(false);
    }
    if timeout == 0 {
        report(&source, "checked", &cursor, false)?;
        return Ok(true);
    }
    let ttl = Duration::from_secs(timeout);
    let deadline = Instant::now() + ttl;
    // Give foreground AX reader threads a small margin past our own deadline so
    // a deadline-boundary check after a wakeup sees a clean timeout instead of
    // a racing EOF. This process exits immediately once wait() returns.
    let reader_ttl = ttl + Duration::from_secs(1);
    let mut pinned = if let Source::Handoff(rule) = &source {
        Some(return_ui::Reader::start(rule, &cursor, reader_ttl)?)
    } else {
        None
    };
    let mut badge = if source.counter_pid().is_some() {
        Some(return_ui::badge::Reader::start(
            &source, &cursor, reader_ttl,
        )?)
    } else {
        None
    };
    let mut candidates = artifact::Candidates::default();
    let mut settle = false;
    let sqlite = source.sqlite();
    let mut check_pending = true;
    while check_pending || Instant::now() < deadline {
        let mut ev = Events::new()?;
        for n in INTERRUPTS {
            ev.cancellation(n)?
        }
        if let Some(pid) = parent_pid {
            parent_alive(parent_pid)?;
            ev.process(pid as usize)?;
            parent_alive(parent_pid)?;
        }
        if interrupted() {
            return Ok(false);
        }
        if let Some(client) = &lease {
            ensure!(client.alive(&ev), "client closed");
        }
        candidates.begin_foreground();
        let prev_position = cursor.position;
        let prev_poll_position = cursor.poll_position;
        let prev_labels = cursor.awaiting_labels.len();
        let prev_requests = cursor.requests.clone();
        let matched = match &source {
            Source::Arrival(rule) => candidates.arrival(rule, 1, &mut cursor, &mut ev)?,
            Source::Handoff(rule) => pinned
                .as_mut()
                .context("missing page reader")?
                .check(rule, &cursor, &ev)?,
            Source::WebBadge(_) | Source::WindowBadge(_) => {
                badge.as_mut().context("missing counter reader")?.check(
                    source.counter_pid().context("missing counter PID")?,
                    &mut cursor,
                    &ev,
                )?
            }
            _ => {
                source.subscribe(home, &cursor, &mut ev)?;
                if matches!(source, Source::Artifact { .. }) {
                    candidates.artifact(("foreground", 1), home, &source, &mut cursor, || {
                        parent_alive(parent_pid)?;
                        Ok(interrupted() || Instant::now() >= deadline)
                    })?
                } else if let Source::HttpJson(rule) = &source {
                    if rule.remaining_seconds(&cursor, now()) > 0 {
                        false
                    } else {
                        rule.check(&mut cursor)?
                    }
                } else {
                    source.check(home, &mut cursor, since, false)?
                }
            }
        };
        parent_alive(parent_pid)?;
        match check_outcome(interrupted(), matched, Instant::now() >= deadline) {
            CheckOutcome::Interrupted => return Ok(false),
            CheckOutcome::Matched => {
                if cursor.badge.is_some_and(|badge| badge.interrupted()) {
                    report(&source, "unavailable", &cursor, false)?;
                    bail!("inbox access interrupted")
                }
                if cursor.badge.is_some_and(|badge| badge.stalled) {
                    report(&source, "stalled", &cursor, false)?;
                    bail!("rotating counter unavailable, check the original page")
                }
                report(&source, "matched", &cursor, include_path)?;
                return Ok(true);
            }
            CheckOutcome::Timeout => break,
            CheckOutcome::Continue => {}
        }
        // A full page of duplicates can advance the cursor without matching.
        // Drain subsequent pages before reporting ready or blocking on kqueue.
        if source.messages()
            && (cursor.position > prev_position
                || cursor.poll_position > prev_poll_position
                || cursor.awaiting_labels.len() < prev_labels
                || cursor.requests != prev_requests)
        {
            check_pending = true;
            continue;
        }
        if ready {
            report(&source, "listening", &cursor, false)?;
            ready = false;
        }
        let mut limit = deadline.saturating_duration_since(Instant::now());
        if let Source::MailSet(filter) = &source
            && let Some(n) = filter.reconcile_seconds
        {
            limit = limit.min(Duration::from_secs(u64::from(n)));
        }
        if let Source::HttpJson(rule) = &source {
            let wait = rule.remaining_seconds(&cursor, now());
            limit = limit.min(Duration::from_secs(wait.max(1) as u64));
        }
        if sqlite && settle {
            limit = limit.min(Duration::from_millis(100));
        }
        let wait_limit = candidates.timeout(limit);
        settle = ev.wait(wait_limit)?;
        if settle && sqlite {
            std::thread::sleep(
                Duration::from_millis(12).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
        check_pending = settle || wait_limit < limit;
    }
    parent_alive(parent_pid)?;
    if !interrupted() {
        report(&source, "timeout", &cursor, false)?;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_match_beats_simultaneous_deadline() {
        assert_eq!(check_outcome(false, true, true), CheckOutcome::Matched);
        assert_eq!(check_outcome(false, true, false), CheckOutcome::Matched);
        assert_eq!(check_outcome(true, true, false), CheckOutcome::Interrupted);
        assert_eq!(check_outcome(true, true, true), CheckOutcome::Interrupted);
        assert_eq!(check_outcome(false, false, true), CheckOutcome::Timeout);
        assert_eq!(check_outcome(false, false, false), CheckOutcome::Continue);
    }
}
