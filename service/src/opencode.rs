//! Observe one local OpenCode session without reading prompts, parts or tool output.
//! Version 1 has an append-only event log. Version 2 records a distinct idle message.
use crate::{
    sources::{Cursor, read_db},
    turn::Ending,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{os::unix::fs::MetadataExt, path::Path};

fn valid_id(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix)
        .is_some_and(|s| s.len() == 26 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}
pub(crate) fn validate(id: &str) -> Result<()> {
    ensure!(valid_id(id, "ses_"), "exact OpenCode session ID required");
    Ok(())
}

enum Format {
    Events,
    Idle,
}
struct Stream {
    db: Connection,
    format: Format,
    binding: String,
    last: i64,
}
fn open(path: &Path, id: &str) -> Result<Stream> {
    validate(id)?;
    let meta = path.symlink_metadata()?;
    let db = read_db(path)?;
    db.execute_batch("BEGIN")?;
    let (format, identity, offset) = match (
        db.table_exists(None, "session")?,
        db.table_exists(None, "session_v2")?,
    ) {
        (true, false) => (
            Format::Events,
            "SELECT time_created FROM session WHERE id=?1 AND time_archived IS NULL AND version LIKE '1.%'",
            "SELECT MAX(seq) FROM event WHERE aggregate_id=?1",
        ),
        (false, true) => (
            Format::Idle,
            "SELECT time_created FROM session_v2 WHERE id=?1 AND time_archived IS NULL AND version LIKE '2.%'",
            "SELECT MAX(seq) FROM session_message WHERE session_id=?1",
        ),
        _ => anyhow::bail!("unrecognized OpenCode database"),
    };
    let start: i64 = db
        .query_row(identity, [id], |r| r.get(0))
        .context("missing or incompatible OpenCode session")?;
    let last: i64 = db
        .query_row(offset, [id], |r| r.get(0))
        .context("OpenCode session has no saved events")?;
    ensure!(start > 0 && last >= 0, "invalid OpenCode session");
    let tag = match format {
        Format::Events => 1,
        Format::Idle => 2,
    };
    let binding = format!("{tag}:{}:{}:{start}", meta.dev(), meta.ino());
    Ok(Stream {
        db,
        format,
        binding,
        last,
    })
}

// OpenCode 1 records 'stop' before it records the completion time. Require
// both on the same update and exclude tool continuations and summaries.
const V1: &str = "
    SELECT seq, json_extract(data,'$.info.id'),
      CASE WHEN json_extract(data,'$.info.error.name')='MessageAbortedError' THEN 'aborted'
           WHEN json_type(data,'$.info.error')='object' THEN 'error'
           ELSE json_extract(data,'$.info.finish') END
    FROM event
    WHERE aggregate_id=?1 AND type='message.updated.1' AND seq>?2
      AND json_extract(data,'$.sessionID')=?1 AND json_extract(data,'$.info.sessionID')=?1
      AND json_extract(data,'$.info.role')='assistant'
      AND COALESCE(json_extract(data,'$.info.summary'),0)=0
      AND json_type(data,'$.info.time.completed')='integer'
      AND json_extract(data,'$.info.time.completed')>0
      AND (json_type(data,'$.info.error')='object'
        OR (json_extract(data,'$.info.error') IS NULL AND json_extract(data,'$.info.finish') IN ('stop','length','error')))
    ORDER BY seq";
const V2: &str = "
    SELECT seq, id, json_extract(data,'$.outcome') FROM session_message
    WHERE session_id=?1 AND type='idle' AND seq>?2
      AND json_type(data,'$.time.created')='integer' AND json_extract(data,'$.time.created')>0
    ORDER BY seq";

pub(crate) fn snapshot(path: &Path, id: &str) -> Result<Cursor> {
    let stream = open(path, id)?;
    // A final message may receive another update after registration. Seed
    // the last terminal key using only a bounded suffix of this session.
    let last = if matches!(stream.format, Format::Events) {
        stream
            .db
            .query_row(
                &format!("{V1} DESC LIMIT 1"),
                params![id, stream.last - 256],
                |row| row.get::<_, String>(1),
            )
            .optional()?
            .map(|key| crate::sources::fingerprint(&key))
    } else {
        None
    };
    Ok(Cursor {
        position: stream.last,
        binding: stream.binding,
        last,
        ..Default::default()
    })
}

pub(crate) fn check(path: &Path, id: &str, cur: &mut Cursor) -> Result<bool> {
    let stream = open(path, id)?;
    ensure!(
        cur.binding == stream.binding && cur.position <= stream.last,
        "OpenCode session changed or history reset"
    );
    if cur.position == stream.last {
        return Ok(false);
    }
    let mut query = stream.db.prepare(match stream.format {
        Format::Events => V1,
        Format::Idle => V2,
    })?;
    let mut rows = query.query(params![id, cur.position])?;
    while let Some(row) = rows.next()? {
        let seq = row.get(0)?;
        let key: String = row.get(1)?;
        let outcome: String = row.get(2)?;
        ensure!(
            valid_id(&key, "msg_"),
            "invalid OpenCode message identifier"
        );
        let ending = match (&stream.format, outcome.as_str()) {
            (Format::Events, "stop") | (Format::Idle, "succeeded") => Ending::Completed,
            (Format::Events, "length" | "aborted")
            | (Format::Idle, "cancelled" | "interrupted" | "aborted") => Ending::Interrupted,
            (Format::Events, "error") | (Format::Idle, "failed") => Ending::Failed,
            _ => anyhow::bail!("unrecognized OpenCode terminal outcome"),
        };
        if cur.observe(seq, vec![(seq, key)]) {
            cur.matches.clear();
            cur.ending = Some(ending);
            return Ok(true);
        }
    }
    cur.position = stream.last;
    Ok(false)
}
