//! Resolve one account's physical folders and optional Gmail-style labels.
//! The high-water mark refers to messages, not labels. A label can be committed
//! later, so remember only row IDs of relevant *new* candidates, never bodies.
use crate::sources::{Cursor, Source, fingerprint};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, HashSet};

const MAX_PENDING: usize = 512;

pub(crate) struct Folders {
    pub binding: String,
    pub stamp: String,
    physical: Vec<i64>,
    labels: Vec<i64>,
    parent: Vec<i64>,
}
fn account(url: &str) -> Result<&str> {
    let (scheme, tail) = url.split_once("://").context("invalid mailbox URL")?;
    let (account, _) = tail.split_once('/').context("invalid folder")?;
    ensure!(
        !account.is_empty() && matches!(scheme, "ews" | "imap"),
        "invalid mail account"
    );
    Ok(&url[..scheme.len() + 3 + account.len()])
}

impl Folders {
    fn selector(src: &Source) -> Result<(&'static str, Vec<rusqlite::types::Value>)> {
        Ok(match src {
            Source::Mail{from,conversation,subject,..} => (
                "AND (?6 IS NULL OR a.address=?6 COLLATE NOCASE)
                 AND (?7 IS NULL OR m.conversation_id=?7)
                 AND (?8 IS NULL OR instr(lower(s.subject),lower(?8))>0)",
                vec![from.clone().map(rusqlite::types::Value::Text).unwrap_or(rusqlite::types::Value::Null),
                     conversation.map(rusqlite::types::Value::Integer).unwrap_or(rusqlite::types::Value::Null),
                     subject.clone().map(rusqlite::types::Value::Text).unwrap_or(rusqlite::types::Value::Null)]),
            Source::MailSet(f) => (
                "AND lower(coalesce(a.address,'')) NOT IN (SELECT value FROM json_each(?6))
                 AND (m.conversation_id IN (SELECT value FROM json_each(?7))
                    OR lower(a.address) IN (SELECT value FROM json_each(?8))
                    OR EXISTS (SELECT 1 FROM json_each(?9) d WHERE lower(a.address) LIKE '%@'||d.value
                        OR lower(a.address) LIKE '%@%.'||d.value)
                    OR EXISTS (SELECT 1 FROM json_each(?10) t WHERE instr(lower(s.subject),t.value)>0))",
                vec![serde_json::to_string(&f.exclude_from)?.into(), serde_json::to_string(&f.conversation)?.into(),
                    serde_json::to_string(&f.from)?.into(), serde_json::to_string(&f.domain)?.into(),
                    serde_json::to_string(&f.subject)?.into()]),
            _ => bail!("not a Mail source"),
        })
    }

    /// Revalidate the entire watch predicate even for another copy with a
    /// previously seen message ID. No body or attachment is ever selected.
    pub(crate) fn reviewed(
        &self,
        db: &Connection,
        src: &Source,
        row: i64,
        since: i64,
    ) -> Result<(String, String, String)> {
        let (selector, values) = Self::selector(src)?;
        let sql = format!("SELECT CAST(coalesce(nullif(m.message_id,0),nullif(m.global_message_id,0),m.rowid) AS TEXT),
             a.address,s.subject,m.mailbox FROM messages m JOIN addresses a ON m.sender=a.rowid
             JOIN subjects s ON s.rowid=m.subject WHERE m.rowid=?1 AND m.date_received>=?2 AND m.deleted=0 {selector}");
        // Slots 3..5 are the subscription's folder selectors. For one row,
        // verify membership directly, including any required label below.
        let args = params![
            row,
            since,
            rusqlite::types::Null,
            rusqlite::types::Null,
            rusqlite::types::Null
        ];
        let (key, from, subject, folder) = db
            .query_row(
                &sql,
                rusqlite::params_from_iter(
                    args.iter()
                        .copied()
                        .chain(values.iter().map(|x| x as &dyn rusqlite::ToSql)),
                ),
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .context("missing reviewed Mail reference")?;
        ensure!(
            self.includes(db, row, folder)?,
            "row outside selected folders"
        );
        Ok((key, from, subject))
    }
    pub(crate) fn includes(&self, db: &Connection, row: i64, folder: i64) -> Result<bool> {
        if self.physical.contains(&folder) {
            return Ok(true);
        }
        if !self.parent.contains(&folder) {
            return Ok(false);
        }
        Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM labels l JOIN mailboxes b ON l.mailbox_id=b.rowid
            WHERE l.message_id=?1 AND b.source=?2 AND l.mailbox_id IN (SELECT value FROM json_each(?3)))",
            params![row,folder,serde_json::to_string(&self.labels)?],|r|r.get(0))?)
    }
    pub fn bind(db: &Connection, src: &Source) -> Result<Self> {
        let folders: &[i64] = match src {
            Source::Mail { mailbox, .. } => std::slice::from_ref(mailbox),
            Source::MailSet(f) => &f.mailboxes,
            _ => bail!("not a Mail source"),
        };
        let has_source: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('mailboxes') WHERE name='source')",
            [],
            |r| r.get(0),
        )?;
        let mut query = db.prepare(if has_source {
            "SELECT url,source FROM mailboxes WHERE rowid=?1"
        } else {
            "SELECT url,NULL FROM mailboxes WHERE rowid=?1"
        })?;
        let mut urls = Vec::new();
        let mut owner = None;
        let mut physical = Vec::new();
        let mut mappings = BTreeMap::new();
        for &id in folders {
            let (url, source): (String, Option<i64>) = query
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .context("missing mailbox")?;
            let scope = account(&url)?;
            ensure!(
                owner.get_or_insert_with(|| scope.to_owned()) == scope,
                "cross-account folder group"
            );
            if let Some(parent) = source.filter(|p| *p != 0) {
                let (base, parent_source): (String, Option<i64>) = query
                    .query_row([parent], |r| Ok((r.get(0)?, r.get(1)?)))
                    .context("missing label source")?;
                ensure!(
                    parent > 0 && parent_source.unwrap_or(0) == 0 && account(&base)? == scope,
                    "invalid label source"
                );
                // Selecting the backing folder already includes all its labels.
                if !folders.contains(&parent) {
                    mappings.insert(id, (parent, base));
                }
            } else {
                physical.push(id);
            }
            urls.push(url);
        }
        let binding = if matches!(src, Source::Mail { .. }) {
            urls.pop().context("missing folder")?
        } else {
            serde_json::to_string(&urls)?
        };
        let stamp = if mappings.is_empty() {
            String::new()
        } else {
            db.prepare("SELECT message_id,mailbox_id FROM labels LIMIT 0")?;
            format!(
                "labels-v1:{}",
                fingerprint(&serde_json::to_string(&mappings)?)
            )
        };
        Ok(Self {
            binding,
            physical,
            stamp,
            labels: mappings.keys().copied().collect(),
            parent: mappings.values().map(|(id, _)| *id).collect(),
        })
    }

    /// The main scan is a bounded rowid range. A separate point lookup handles
    /// late labels even when no new message was inserted since the last read.
    pub fn check(
        &self,
        db: &Connection,
        src: &Source,
        c: &mut Cursor,
        high: i64,
        since: i64,
    ) -> Result<bool> {
        ensure!(c.binding == self.binding, "mailbox binding changed");
        ensure!(
            c.stamp == self.stamp,
            "mailbox label binding changed, review before re-registering"
        );
        ensure!(
            c.awaiting_labels.len() <= MAX_PENDING
                && (c.awaiting_labels.is_empty() || !self.labels.is_empty()),
            "invalid label checkpoint"
        );
        if c.position == high && c.awaiting_labels.is_empty() {
            return Ok(false);
        }
        let direct = serde_json::to_string(&self.physical)?;
        let parent = serde_json::to_string(&self.parent)?;
        let labels = serde_json::to_string(&self.labels)?;
        let membership = if self.labels.is_empty() {
            "1"
        } else {
            "(m.mailbox IN (SELECT value FROM json_each(?3)) OR EXISTS (
                SELECT 1 FROM labels l JOIN mailboxes b ON b.rowid=l.mailbox_id
                WHERE l.message_id=m.rowid AND b.source=m.mailbox
                AND l.mailbox_id IN (SELECT value FROM json_each(?5))))"
        };
        // Query text comes exclusively from constants. All selectors and IDs
        // are bound parameters. Re-check every filter when a label arrives.
        let (selector, values) = Self::selector(src)?;
        let mut hits = Vec::new();
        let mut muted = HashSet::new();
        let policy = c.quiet.as_ref().filter(|q| q.count() > 0);
        if let Some(q) = policy {
            q.validate()?;
        }
        let columns = if policy.is_some() {
            ",a.address,s.subject"
        } else {
            ""
        };
        let mut pending = Vec::new();
        let mut position = high;
        for previous in [true, false] {
            if (previous && c.awaiting_labels.is_empty()) || (!previous && high == c.position) {
                continue;
            }
            let (range, first) = if previous {
                (
                    "m.rowid IN (SELECT value FROM json_each(?1))",
                    rusqlite::types::Value::Text(serde_json::to_string(&c.awaiting_labels)?),
                )
            } else {
                ("m.rowid>?1", rusqlite::types::Value::Integer(c.position))
            };
            let sql = format!("SELECT m.rowid, CAST(coalesce(nullif(m.message_id,0),nullif(m.global_message_id,0),m.rowid) AS TEXT),{membership}{columns}
                FROM messages m NOT INDEXED LEFT JOIN addresses a ON m.sender=a.rowid LEFT JOIN subjects s ON s.rowid=m.subject
                WHERE {range} AND m.date_received>=?2 AND m.deleted=0
                AND (m.mailbox IN (SELECT value FROM json_each(?3)) OR m.mailbox IN (SELECT value FROM json_each(?4)))
                {selector} ORDER BY m.rowid ASC");
            let mut query = db.prepare(&sql)?;
            let args = params![first, since, direct, parent, labels];
            let mut rows = query.query(rusqlite::params_from_iter(
                args.iter()
                    .copied()
                    .chain(values.iter().map(|x| x as &dyn rusqlite::ToSql)),
            ))?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                if row.get::<_, bool>(2)? {
                    if hits.len() == 128 {
                        if previous {
                            pending.push(id);
                            continue;
                        }
                        position = id - 1;
                        break;
                    }
                    hits.push((id, row.get(1)?));
                    if let Some(q) = policy
                        && let (Ok(from), Ok(subject)) =
                            (row.get_ref(3)?.as_str(), row.get_ref(4)?.as_str())
                        && q.matches(from, subject)
                    {
                        muted.insert(id);
                    }
                } else {
                    pending.push(id);
                }
                ensure!(
                    pending.len() <= MAX_PENDING,
                    "too many unresolved label candidates"
                );
            }
        }
        c.awaiting_labels = pending;
        let hit = c.observe(position, hits);
        if hit && let Some(q) = c.quiet.as_mut() {
            return Ok(q.filter(&mut c.matches, &muted));
        }
        Ok(hit)
    }
}
