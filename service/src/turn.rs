//! Observe an existing session without mutating its settings, transcript or
//! provider. Completion is a hint to verify the result in that source session.
//! Unknown records and intermediate tool calls never count as a final answer.
use crate::{
    events::Events,
    journal,
    sources::{Cursor, read_db},
    usage,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize, de::IgnoredAny};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// A foreground receipt must be a new, visible assistant message in this
/// exact rollout. Tool echoes, user quotes and later turns cannot acknowledge it.
pub fn codex_receipt(home: &Path, session: &str, after: &Cursor, expected: &str) -> Result<bool> {
    let path = usage::path(home, session, &after.binding)?;
    let mut cursor = after.clone();
    let mut found = false;
    journal::follow(&path, &mut cursor, 64 * 1024, |entry, _| {
        if !entry.maybe_has(b"message") && !entry.maybe_has(b"event_msg") {
            return Ok(false);
        }
        let Some(row) = entry.decode::<serde_json::Value>()? else {
            return Ok(false);
        };
        let p = &row["payload"];
        if row["type"] == "event_msg"
            && matches!(
                p["type"].as_str(),
                Some("task_complete" | "turn_aborted" | "task_started")
            )
        {
            return Ok(true);
        }
        found = row["type"] == "response_item"
            && p["type"] == "message"
            && p["role"] == "assistant"
            && p["status"] == "completed"
            && matches!(p["phase"].as_str(), Some("commentary" | "final_answer"))
            && p["content"].as_array().is_some_and(|parts| {
                parts.len() == 1
                    && parts[0]["type"] == "output_text"
                    && parts[0]["text"]
                        .as_str()
                        .is_some_and(|text| text.trim() == expected.trim())
            });
        Ok(found)
    })?;
    Ok(found)
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Harness {
    Codex,
    Agy,
    AgyApp,
    AgyIde,
    Claude,
    Hermes,
    Grok,
    Opencode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    Completed,
    Interrupted,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, clap::Args)]
pub struct Turn {
    #[arg(long, value_enum)]
    pub harness: Harness,
    /// Exact existing local conversation ID, never a title or "latest".
    #[arg(long)]
    pub from_session: String,
    /// Hermes only. Select one named local profile, independently of the target.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_profile: Option<String>,
    /// Exact existing Claude Code transcript or Grok Build session events.jsonl.
    #[arg(long)]
    pub transcript: Option<PathBuf>,
}

pub fn hermes_profile(home: &Path, profile: &str) -> Result<PathBuf> {
    ensure!(
        (1..=64).contains(&profile.len())
            && profile.as_bytes()[0].is_ascii_alphanumeric()
            && profile
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b)),
        "use an exact lowercase Hermes profile"
    );
    let root = home.join(".hermes");
    let dir = if profile == "default" {
        root
    } else {
        root.join("profiles").join(profile)
    };
    ensure!(
        dir.is_dir() && dir.canonicalize()? == dir,
        "expected an existing local Hermes profile"
    );
    Ok(dir)
}

pub fn hermes_id(id: &str) -> Result<()> {
    ensure!(
        id.strip_prefix("local-").is_some_and(|s| s.len() == 64
            && s.bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))),
        "exact local Hermes session ID required"
    );
    Ok(())
}

impl Turn {
    pub fn normalize(&mut self) -> Result<()> {
        self.validate()?;
        if self.from_profile.as_deref() == Some("default") {
            self.from_profile = None;
        }
        if let Some(path) = &mut self.transcript {
            ensure!(
                path.symlink_metadata()?.is_file(),
                "regular transcript required"
            );
            *path = path.canonicalize()?;
        }
        Ok(())
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.harness, Harness::Claude | Harness::Grok) == self.transcript.is_some(),
            "use --transcript only and always for Claude Code or Grok Build"
        );
        if self.harness == Harness::Hermes {
            return hermes_id(&self.from_session);
        }
        ensure!(
            self.from_profile.is_none(),
            "--from-profile is for Hermes only"
        );
        if self.harness == Harness::Opencode {
            return crate::opencode::validate(&self.from_session);
        }
        ensure!(
            Uuid::parse_str(&self.from_session)?.to_string() == self.from_session,
            "exact session UUID required"
        );
        Ok(())
    }
    fn path(&self, home: &Path, cur: &Cursor) -> Result<PathBuf> {
        self.validate()?;
        let root = home.canonicalize()?;
        let path = match self.harness {
            Harness::Codex => return usage::path(home, &self.from_session, &cur.binding),
            Harness::Hermes => {
                hermes_profile(&root, self.from_profile.as_deref().unwrap_or("default"))?
                    .join("state.db")
            }
            Harness::Opencode => root.join(".local/share/opencode/opencode.db"),
            Harness::Grok => {
                let p = self.transcript.as_ref().context("missing Grok event log")?;
                let session = p.parent().context("missing Grok session")?;
                ensure!(
                    p.file_name().is_some_and(|n| n == "events.jsonl")
                        && session
                            .file_name()
                            .is_some_and(|n| n == self.from_session.as_str())
                        && session.parent().and_then(Path::parent)
                            == Some(root.join(".grok/sessions").as_path()),
                    "Grok Build event log must match the selected project and session"
                );
                p.clone()
            }
            Harness::Claude => {
                let p = self.transcript.as_ref().context("missing transcript")?;
                let expected = format!("{}.jsonl", self.from_session);
                ensure!(
                    p.starts_with(&root)
                        && p.parent()
                            .and_then(Path::parent)
                            .and_then(Path::file_name)
                            .is_some_and(|n| n == "projects")
                        && p.file_name().is_some_and(|s| s == expected.as_str()),
                    "Claude Code transcript must match its project and session"
                );
                p.clone()
            }
            harness => {
                let folder = match harness {
                    Harness::Agy => "antigravity-cli",
                    Harness::AgyApp => "antigravity",
                    Harness::AgyIde => "antigravity-ide",
                    _ => unreachable!(),
                };
                root.join(".gemini")
                    .join(folder)
                    .join("brain")
                    .join(&self.from_session)
                    .join(".system_generated/logs/transcript.jsonl")
            }
        };
        ensure!(path.canonicalize()? == path, "linked transcript location");
        Ok(path)
    }
    pub fn subscribe(&self, home: &Path, cur: &Cursor, events: &mut Events) -> Result<()> {
        let path = self.path(home, cur)?;
        events.optional(&path)?;
        match self.harness {
            Harness::Hermes => events.optional(&path.with_file_name("state.db-wal"))?,
            Harness::Opencode => events.optional(&path.with_file_name("opencode.db-wal"))?,
            _ => {}
        }
        Ok(())
    }
    fn hermes(&self, p: &Path) -> Result<(Connection, String, i64)> {
        let db = read_db(p)?;
        db.execute_batch("BEGIN")?;
        let identity: String = db
            .query_row(
                "SELECT source||'/'||CAST(started_at AS TEXT) FROM sessions
                WHERE id=?1 AND source IN ('cli','oneshot') AND archived=0",
                [&self.from_session],
                |r| r.get(0),
            )
            .context("missing local Hermes session")?;
        let last = db.query_row("SELECT COALESCE(MAX(id),0) FROM messages", [], |r| r.get(0))?;
        Ok((db, identity, last))
    }
    pub fn snapshot(&self, home: &Path) -> Result<Cursor> {
        self.validate()?;
        if self.harness == Harness::Codex {
            return usage::codex_snapshot(home, &self.from_session);
        }
        let path = self.path(home, &Cursor::default())?;
        if self.harness == Harness::Opencode {
            return crate::opencode::snapshot(&path, &self.from_session);
        }
        if self.harness == Harness::Hermes {
            let (_, binding, position) = self.hermes(&path)?;
            return Ok(Cursor {
                position,
                binding,
                ..Default::default()
            });
        }
        journal::snapshot(&path, self.from_session.clone())
    }
    pub fn check(&self, home: &Path, cur: &mut Cursor) -> Result<bool> {
        let path = self.path(home, cur)?;
        if self.harness == Harness::Opencode {
            return crate::opencode::check(&path, &self.from_session, cur);
        }
        if self.harness == Harness::Hermes {
            let (db, binding, last) = self.hermes(&path)?;
            ensure!(
                binding == cur.binding && last >= cur.position,
                "Hermes session changed or index reset"
            );
            if last == cur.position {
                return Ok(false);
            }
            let mut query = db.prepare(
                "SELECT id,finish_reason FROM messages NOT INDEXED
                WHERE id>?1 AND session_id=?2 AND active=1 AND role='assistant'
                AND finish_reason IN ('stop','length','error','cancelled','interrupted')
                ORDER BY id LIMIT 1",
            )?;
            let mut rows = query.query(params![cur.position, self.from_session])?;
            if let Some(row) = rows.next()? {
                cur.position = row.get(0)?;
                cur.ending = Some(match row.get::<_, String>(1)?.as_str() {
                    "stop" => Ending::Completed,
                    "error" => Ending::Failed,
                    _ => Ending::Interrupted,
                });
                return Ok(true);
            }
            cur.position = last;
            return Ok(false);
        }
        journal::follow(&path, cur, 64 * 1024, |line, c| {
            let Some((id, ending)) = self.ending(line)? else {
                return Ok(false);
            };
            let hit = c.observe(c.position, vec![(c.position, id)]);
            if hit {
                c.matches.clear();
                c.ending = Some(ending);
            }
            Ok(hit)
        })
    }

    fn ending(&self, line: journal::Entry<'_>) -> Result<Option<(String, Ending)>> {
        if self.harness == Harness::Grok {
            // Tool completion and phase changes also appear in the same stream.
            // Only the explicit terminal event can represent a finished turn.
            #[derive(Deserialize)]
            struct Event {
                #[serde(rename = "type")]
                kind: String,
                ts: String,
                outcome: String,
            }
            let Some(event) = line.decode::<Event>()? else {
                return Ok(None);
            };
            if event.kind != "turn_ended"
                || !(20..=40).contains(&event.ts.len())
                || !event.ts.ends_with('Z')
                || !event.ts.contains('T')
                || !event
                    .ts
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b"-:TZ.".contains(&b))
            {
                return Ok(None);
            }
            let ending = match event.outcome.as_str() {
                "completed" => Ending::Completed,
                "interrupted" | "cancelled" => Ending::Interrupted,
                "failed" | "error" => Ending::Failed,
                _ => return Ok(None),
            };
            return Ok(Some((event.ts, ending)));
        }
        let Some(item) = line.decode::<Record>()? else {
            return Ok(None);
        };
        let value = match self.harness {
            Harness::Codex if item.kind == "event_msg" => {
                let Some(payload) = item.payload else {
                    return Ok(None);
                };
                let ending = match payload.kind.as_str() {
                    "task_complete" => Ending::Completed,
                    "turn_aborted" => Ending::Interrupted,
                    _ => return Ok(None),
                };
                payload
                    .turn_id
                    .filter(|s| Uuid::parse_str(s).is_ok())
                    .map(|id| (id, ending))
            }
            Harness::Claude if item.kind == "assistant" && item.sidechain == Some(false) => {
                if item.session_id.as_deref() != Some(&self.from_session) {
                    bail!("Claude session mismatch")
                }
                let Some(msg) = item.message else {
                    return Ok(None);
                };
                if msg.role != "assistant" {
                    return Ok(None);
                }
                let ending = match msg.stop_reason.as_deref() {
                    Some("end_turn" | "stop_sequence") => Ending::Completed,
                    Some("max_tokens") => Ending::Interrupted,
                    Some("refusal") => Ending::Failed,
                    _ => return Ok(None),
                };
                msg.id
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                    .map(|id| (id, ending))
            }
            Harness::Agy | Harness::AgyApp | Harness::AgyIde
                if item.kind == "PLANNER_RESPONSE"
                    && item.status.as_deref() == Some("DONE")
                    && item.source.as_deref() == Some("MODEL")
                    && item.tool_calls.is_none()
                    && item.content.is_some() =>
            {
                item.step_index.map(|n| (n.to_string(), Ending::Completed))
            }
            _ => None,
        };
        Ok(value)
    }
}
#[derive(Deserialize)]
struct Record {
    #[serde(rename = "type")]
    kind: String,
    payload: Option<Payload>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    #[serde(rename = "isSidechain")]
    sidechain: Option<bool>,
    message: Option<Message>,
    source: Option<String>,
    status: Option<String>,
    step_index: Option<u64>,
    tool_calls: Option<IgnoredAny>,
    content: Option<IgnoredAny>,
}
#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: String,
    turn_id: Option<String>,
}
#[derive(Deserialize)]
struct Message {
    role: String,
    id: Option<String>,
    stop_reason: Option<String>,
}
