//! Observe first-party Codex usage metadata from one explicitly selected rollout.
//! Treat this as a hint only. The caller must verify eligibility with the
//! provider. Reading a snapshot never redeems a reset or grants permissions.
use crate::sources::{Cursor, read_db};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

const LINE_LIMIT: usize = 64 * 1024;

pub fn validate(thread: &str, percent: u8) -> Result<()> {
    ensure!(
        Uuid::parse_str(thread)?.to_string() == thread && (1..=100).contains(&percent),
        "invalid usage threshold or thread"
    );
    Ok(())
}

pub fn path(home: &Path, thread: &str, relative: &str) -> Result<PathBuf> {
    let root = home.canonicalize()?.join(".codex/sessions");
    let file = Path::new(relative);
    ensure!(
        file.components().all(|c| matches!(c, Component::Normal(_)))
            && file.file_name().and_then(|n| n.to_str()).is_some_and(
                |s| s.starts_with("rollout-") && s.ends_with(&format!("-{thread}.jsonl"))
            ),
        "invalid Codex session location"
    );
    let full = root.join(file);
    ensure!(full.canonicalize()? == full, "linked Codex session");
    Ok(full)
}

pub fn snapshot(home: &Path, thread: &str, percent: u8) -> Result<Cursor> {
    validate(thread, percent)?;
    codex_snapshot(home, thread)
}
pub fn codex_snapshot(home: &Path, thread: &str) -> Result<Cursor> {
    let db = read_db(&home.join(".codex/state_5.sqlite"))?;
    let rollout: String = db
        .query_row(
            "SELECT rollout_path FROM threads WHERE id=?1 AND archived=0",
            [thread],
            |r| r.get(0),
        )
        .context("active Codex thread required")?;
    let sessions = home.join(".codex/sessions");
    let canonical = home.canonicalize()?.join(".codex/sessions");
    let binding = Path::new(&rollout)
        .strip_prefix(&sessions)
        .or_else(|_| Path::new(&rollout).strip_prefix(&canonical))?
        .to_str()
        .context("session path is not UTF-8")?
        .to_owned();
    crate::journal::snapshot(&path(home, thread, &binding)?, binding)
}
#[derive(Deserialize)]
struct Record {
    #[serde(rename = "type")]
    kind: String,
    payload: Payload,
}
#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: String,
    rate_limits: Option<Limits>,
}
#[derive(Deserialize)]
struct Limits {
    limit_id: String,
    primary: Option<Window>,
    secondary: Option<Window>,
}
#[derive(Deserialize)]
struct Window {
    window_minutes: i64,
    used_percent: f64,
}

fn sample(line: crate::journal::Entry<'_>, percent: u8) -> Result<Option<Sample>> {
    if !line.maybe_has(b"token_count") {
        return Ok(None);
    }
    let Some(record) = line.decode::<Record>()? else {
        return Ok(None);
    };
    if record.kind != "event_msg" || record.payload.kind != "token_count" {
        return Ok(None);
    }
    let Some(limits) = record.payload.rate_limits else {
        return Ok(None);
    };
    if limits.limit_id != "codex" {
        return Ok(None);
    }
    let mut high = Vec::new();
    let mut seen = Vec::new();
    for window in [limits.primary, limits.secondary].into_iter().flatten() {
        if matches!(window.window_minutes, 300 | 10080)
            && (0.0..=100.0).contains(&window.used_percent)
        {
            seen.push(window.window_minutes);
            if window.used_percent >= f64::from(percent) && !high.contains(&window.window_minutes) {
                high.push(window.window_minutes)
            }
        }
    }
    Ok((!seen.is_empty()).then_some(Sample { high, seen }))
}

struct Sample {
    high: Vec<i64>,
    seen: Vec<i64>,
}
impl Sample {
    fn observe(self, cur: &mut Cursor) -> bool {
        // Remember each core window separately. If a partial report omits an
        // earlier high window, it cannot establish that usage dropped.
        let was_high = cur.last.is_some();
        let mut active = match cur.last.as_deref() {
            Some("300") => vec![300],
            Some("10080") => vec![10080],
            Some("both") => vec![300, 10080],
            _ => Vec::new(),
        };
        active.retain(|n| !self.seen.contains(n));
        active.extend_from_slice(&self.high);
        cur.last = match active.as_slice() {
            [] => None,
            [one] => Some(one.to_string()),
            _ => Some("both".into()),
        };
        if !was_high && !self.high.is_empty() {
            cur.matches = self.high;
            return true;
        }
        false
    }
}

pub fn check(home: &Path, thread: &str, percent: u8, cur: &mut Cursor) -> Result<bool> {
    validate(thread, percent)?;
    crate::journal::follow(
        &path(home, thread, &cur.binding)?,
        cur,
        LINE_LIMIT,
        |line, cur| Ok(sample(line, percent)?.is_some_and(|s| s.observe(cur))),
    )
}
