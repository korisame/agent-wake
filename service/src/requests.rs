//! Beeper can commit a new chat's request flag separately from the message.
//! Keep the registration floor and advance only the rooms actually observed.
//! This also catches a flag arriving after another room's newer message.
use crate::events::Events;
use crate::sources::{App, Cursor, Source, fingerprint, mark, read_db};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

// Bound the serialized checkpoint below the job size limit. Never silently
// evict a receipt and redeliver history when a room becomes pending again.
const MAX_ROOMS: usize = 1536;
const PAGE: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    floor: i64,
    through: BTreeMap<String, i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_without_message: Vec<i64>,
    #[serde(default)]
    pub messages_only: bool,
}

pub(crate) fn validate(account: &str) -> Result<()> {
    ensure!(
        !account.is_empty()
            && account.len() <= 512
            && account.trim() == account
            && !account.chars().any(char::is_control)
            && !account.contains(['*', '?']),
        "exact Beeper account required"
    );
    Ok(())
}

// Do not infer pending state from features.message_request (a capability),
// unread state, low priority, or the message type HIDDEN (a service event).
fn binding(db: &Connection, account: &str) -> Result<String> {
    validate(account)?;
    let receiver: Option<String> = db
        .query_row(
            r#"SELECT CAST(json_extract(thread,'$.extra.bridge.channel."fi.mau.receiver"') AS TEXT)
           FROM threads WHERE accountID=?1
           AND json_type(thread,'$.extra.bridge.channel')='object' LIMIT 1"#,
            [account],
            |r| r.get(0),
        )
        .context("unknown account or missing Beeper bridge metadata")?;
    Ok(fingerprint(&serde_json::to_string(&(account, receiver))?))
}

pub(crate) fn snapshot(db: &Connection, account: &str, after: Option<i64>) -> Result<Cursor> {
    let high = mark(db, App::Beeper)?;
    let floor = after.unwrap_or(high);
    ensure!((0..=high).contains(&floor), "invalid cursor");
    let binding = binding(db, account)?;
    let through = pending(db, account, &binding)?
        .iter()
        .map(|room| (fingerprint(&room.room), floor))
        .collect();
    Ok(Cursor {
        binding,
        position: floor,
        requests: Some(Box::new(Checkpoint {
            floor,
            through,
            pending_without_message: Vec::new(),
            messages_only: false,
        })),
        ..Default::default()
    })
}

struct Room {
    chat: i64,
    room: String,
}

fn pending(db: &Connection, account: &str, bound: &str) -> Result<Vec<Room>> {
    ensure!(binding(db, account)? == bound, "request account changed");
    let mut stmt = db.prepare(
        r#"SELECT rowid,threadID,CAST(json_extract(thread,'$.extra.bridge.channel."fi.mau.receiver"') AS TEXT)
           FROM threads WHERE accountID=?1
           AND instr(thread,'com.beeper.message_request')>0
           AND json_type(thread,'$.extra.bridge.channel."com.beeper.message_request"')='true'
           ORDER BY rowid LIMIT ?2"#,
    )?;
    let mut rows = stmt.query(params![account, MAX_ROOMS as i64 + 1])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let receiver: Option<String> = row.get(2)?;
        ensure!(
            fingerprint(&serde_json::to_string(&(account, receiver))?) == bound,
            "conflicting Beeper receiver"
        );
        ensure!(result.len() < MAX_ROOMS, "too many pending request chats");
        result.push(Room {
            chat: row.get(0)?,
            room: row.get(1)?,
        });
    }
    Ok(result)
}

pub(crate) fn check(
    db: &Connection,
    account: &str,
    cur: &mut Cursor,
    high: i64,
    since: i64,
) -> Result<bool> {
    let rooms = pending(db, account, &cur.binding)?;
    observe(db, &rooms, cur, high, since)
}

fn observe(
    db: &Connection,
    rooms: &[Room],
    cur: &mut Cursor,
    high: i64,
    since: i64,
) -> Result<bool> {
    let state = cur
        .requests
        .as_mut()
        .context("missing request checkpoint")?;
    ensure!(
        (0..=high).contains(&cur.position)
            && (0..=cur.position).contains(&state.floor)
            && state.through.len() <= MAX_ROOMS
            && state.through.iter().all(|(key, last)| key.len() == 64
                && key.bytes().all(|b| b.is_ascii_hexdigit())
                && (state.floor..=cur.position).contains(last)),
        "invalid or reset request index"
    );
    let mut stmt = db.prepare(
        "SELECT id,eventID FROM mx_room_messages
         WHERE roomID=?1 AND id>?2 AND timestamp>=?3
         AND isSentByMe=0 AND isDeleted=0 AND isDetached=0
         AND type NOT IN ('HIDDEN','MEMBERSHIP','REACTION','NOTICE','REDACTION','TYPING','READ_RECEIPT')
         ORDER BY id LIMIT ?4"
    )?;
    let mut batch = Vec::new();
    let mut empty = Vec::new();
    let mut placeholder = db.prepare(
        "SELECT NOT EXISTS(SELECT 1 FROM mx_room_messages WHERE roomID=?1
         AND (isSentByMe<>0 OR isDeleted<>0 OR isDetached<>0 OR timestamp<?2
              OR type NOT IN ('NOTICE','HIDDEN')))",
    )?;
    for room in rooms {
        let key = fingerprint(&room.room);
        let start = *state.through.get(&key).unwrap_or(&state.floor);
        let mut rows = stmt.query(params![
            room.room,
            start,
            since.saturating_mul(1000),
            PAGE as i64 + 1
        ])?;
        let before = batch.len();
        while let Some(row) = rows.next()? {
            batch.push((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, key.clone()));
        }
        // A newly flagged room can arrive before its contents. Only the
        // bridge flag establishes a request. A notice alone cannot do so.
        if !state.messages_only
            && batch.len() == before
            && !state.through.contains_key(&key)
            && placeholder.query_row(params![room.room, since.saturating_mul(1000)], |r| {
                r.get::<_, bool>(0)
            })?
        {
            empty.push((room.chat, key));
        }
        batch.sort_unstable_by_key(|hit| hit.0);
        batch.truncate(PAGE + 1);
    }
    let mut hits = Vec::new();
    state.pending_without_message.clear();
    for (chat, key) in empty.into_iter().take(PAGE) {
        state.through.insert(key, state.floor);
        state.pending_without_message.push(chat);
    }
    for (id, event, key) in batch.into_iter().take(PAGE) {
        state.through.insert(key, id);
        hits.push((id, event));
    }
    ensure!(
        state.through.len() <= MAX_ROOMS,
        "request receipt limit reached"
    );
    let queue_changed = !state.pending_without_message.is_empty();
    // Per-room watermarks handle paging, even for a late ID below position.
    Ok(cur.observe(high, hits) || queue_changed)
}

#[derive(Serialize)]
struct Reference {
    message_id: i64,
    chat_id: i64,
}

#[derive(Serialize)]
pub struct Report {
    position: i64,
    pending_chats: Vec<i64>,
    pending_without_message: Vec<i64>,
    matches: Vec<Reference>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    queued_reply_slots: Vec<usize>,
    hidden_distinguishable: bool,
}

// Resolve only the rows just observed, under the very same read transaction.
fn references(db: &Connection, account: &str, ids: &[i64]) -> Result<Vec<Reference>> {
    let mut stmt = db.prepare(
        "SELECT m.id,t.rowid FROM mx_room_messages m JOIN threads t ON t.threadID=m.roomID
         WHERE t.accountID=?1 AND m.id IN (SELECT value FROM json_each(?2)) ORDER BY m.id",
    )?;
    let result = stmt
        .query_map(params![account, serde_json::to_string(ids)?], |row| {
            Ok(Reference {
                message_id: row.get(0)?,
                chat_id: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(result.len() == ids.len(), "request reference changed");
    Ok(result)
}

/// One read-only foreground check. No state files, GUI lifecycle or delivery.
pub fn inspect(
    home: &Path,
    account: String,
    after: Option<i64>,
    wait: Duration,
    since: i64,
) -> Result<Report> {
    inspect_with_replies(home, &account, after, wait, since, |_| Ok(Vec::new()))
}

/// Also subscribe to selected local receipts before each read. A reply and
/// an incoming request can be ready together, so always inspect both.
pub fn inspect_with_replies(
    home: &Path,
    account: &str,
    after: Option<i64>,
    wait: Duration,
    since: i64,
    mut replies: impl FnMut(&mut Events) -> Result<Vec<usize>>,
) -> Result<Report> {
    let source = Source::BeeperRequests {
        account: account.to_owned(),
    };
    let deadline = Instant::now() + wait;
    let mut cur = Cursor::default();
    let mut settle = false;
    loop {
        let mut ev = Events::new()?;
        source.subscribe(home, &cur, &mut ev)?;
        let queued_reply_slots = replies(&mut ev)?;
        let drained = {
            let db = read_db(&App::Beeper.db(home))?;
            db.execute_batch("BEGIN")?;
            if cur.requests.is_none() {
                cur = snapshot(&db, account, after)?;
            }
            let rooms = pending(&db, account, &cur.binding)?;
            let high = mark(&db, App::Beeper)?;
            let before_pos = cur.position;
            let before_requests = cur.requests.clone();
            if observe(
                &db,
                &rooms,
                &mut cur,
                high,
                if after.is_none() { since } else { 0 },
            )? || !queued_reply_slots.is_empty()
                || Instant::now() >= deadline
            {
                return Ok(Report {
                    position: cur.position,
                    pending_chats: rooms.iter().map(|r| r.chat).collect(),
                    pending_without_message: cur
                        .requests
                        .context("missing request checkpoint")?
                        .pending_without_message,
                    matches: references(&db, account, &cur.matches)?,
                    queued_reply_slots,
                    hidden_distinguishable: false,
                });
            }
            cur.position > before_pos || cur.requests != before_requests
        };
        if drained {
            continue;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let timeout = if settle {
            remaining.min(Duration::from_millis(100))
        } else {
            remaining
        };
        settle = ev.wait(timeout)?;
        if settle {
            std::thread::sleep(Duration::from_millis(12).min(remaining));
        }
    }
}
