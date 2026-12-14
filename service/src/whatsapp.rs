//! Read-only metadata for one existing direct chat in the macOS WhatsApp app.
//! No keys, account settings, message bodies, previews, avatars or attachments.
//! This is a local, version-dependent index. Refuse ambiguous or replaced chats.
use crate::sources::{Cursor, fingerprint, read_db};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const ROOT: &str = "Library/Group Containers/group.net.whatsapp.WhatsApp.shared";
const EPOCH: i64 = 978307200;
pub fn path(home: &Path) -> PathBuf {
    home.join(ROOT).join("ChatStorage.sqlite")
}

pub fn normalize(value: &mut String) -> Result<()> {
    if let Some(v) = value.strip_prefix('+') {
        *value = v.to_string();
    }
    ensure!(
        (6..=15).contains(&value.len())
            && !value.starts_with('0')
            && value.bytes().all(|b| b.is_ascii_digit()),
        "use one international WhatsApp number, country code and digits only"
    );
    Ok(())
}

fn open(home: &Path) -> Result<(Connection, String)> {
    let file = path(&home.canonicalize()?);
    ensure!(
        file.canonicalize()
            .context("WhatsApp local chat index unavailable")?
            == file,
        "linked WhatsApp index"
    );
    let m = fs::symlink_metadata(&file)?;
    let db = read_db(&file)?;
    db.execute_batch("BEGIN")?;
    let latest = fs::symlink_metadata(&file)?;
    ensure!(
        (m.dev(), m.ino()) == (latest.dev(), latest.ino()),
        "index replaced while opening"
    );
    Ok((db, format!("{}:{}", m.dev(), m.ino())))
}

// Core Data can reserve primary keys in a separate transaction. Advancing to
// Z_MAX at that point would lose the message when the insert commits later.
fn marks(db: &Connection) -> Result<(i64, i64)> {
    let (allocated, committed): (i64, i64) = db
        .query_row(
            "SELECT Z_MAX,coalesce((SELECT max(Z_PK) FROM ZWAMESSAGE),0)
             FROM Z_PRIMARYKEY WHERE Z_NAME='WAMessage'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .context("unsupported WhatsApp index")?;
    ensure!(
        (0..=allocated).contains(&committed),
        "invalid WhatsApp cursor"
    );
    Ok((allocated, committed))
}
pub fn mark(home: &Path) -> Result<i64> {
    Ok(marks(&open(home)?.0)?.1)
}

// The same contact may be represented by a phone JID or a newer local ID.
// Resolve only the requested number, never enumerate the address book.
fn local_id(home: &Path, phone: &str) -> Result<Option<String>> {
    let file = home.join(ROOT).join("ContactsV2.sqlite");
    if !file.try_exists()? {
        return Ok(None);
    }
    let db = read_db(&file)?;
    let mut stmt = db.prepare(
        "SELECT DISTINCT ZLID FROM ZWAADDRESSBOOKCONTACT
        WHERE ZPHONENUMBER IN (?1,?2) AND ZLID IS NOT NULL AND ZLID<>'' LIMIT 2",
    )?;
    let mut ids = stmt
        .query_map(params![phone, format!("+{phone}")], |r| {
            r.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(ids.len() <= 1, "ambiguous WhatsApp contact");
    let id = ids.pop();
    if let Some(value) = &id {
        ensure!(
            value.strip_suffix("@lid").is_some_and(
                |n| (1..=32).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
            ),
            "unrecognized WhatsApp contact mapping"
        );
    }
    Ok(id)
}
fn key(identity: &str, row: i64, peer: &str) -> String {
    fingerprint(&format!("direct-v1/{identity}/{row}/{peer}"))
}

pub fn snapshot(home: &Path, phone: &str, after: Option<i64>) -> Result<Cursor> {
    let mut phone = phone.to_owned();
    normalize(&mut phone)?;
    let (db, identity) = open(home)?;
    let peer = format!("{phone}@s.whatsapp.net");
    let lid = local_id(home, &phone)?;
    let mut stmt = db.prepare(
        "SELECT Z_PK,ZCONTACTJID FROM ZWACHATSESSION
        WHERE ZSESSIONTYPE=0 AND ZREMOVED=0 AND ZHIDDEN=0 AND ZCONTACTJID IN (?1,?2) LIMIT 2",
    )?;
    let mut chats = stmt
        .query_map(params![peer, lid], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(
        chats.len() == 1,
        "expected one existing direct chat in WhatsApp for Mac"
    );
    let (row, jid) = chats.pop().context("WhatsApp chat unavailable")?;
    let (allocated, committed) = marks(&db)?;
    let position = after.unwrap_or(committed);
    ensure!(
        row > 0 && (0..=allocated).contains(&position),
        "invalid chat or high-water mark"
    );
    Ok(Cursor {
        position,
        // Retain the first committed mark independently of the moving cursor.
        binding: format!("{row}:{position}"),
        stamp: key(&identity, row, &jid),
        ..Default::default()
    })
}

pub fn check(home: &Path, chat_key: &str, cur: &mut Cursor, since: i64) -> Result<bool> {
    let (db, identity) = open(home)?;
    let (row, floor) = cur
        .binding
        .split_once(':')
        .context("missing WhatsApp baseline")?;
    let (row, floor) = (row.parse::<i64>()?, floor.parse::<i64>()?);
    let peer: String = db
        .query_row(
            "SELECT ZCONTACTJID FROM ZWACHATSESSION
        WHERE Z_PK=?1 AND ZSESSIONTYPE=0 AND ZREMOVED=0 AND ZHIDDEN=0",
            [row],
            |r| r.get(0),
        )
        .optional()?
        .context("WhatsApp chat is no longer available")?;
    ensure!(
        row > 0 && key(&identity, row, &peer) == cur.stamp && chat_key == cur.stamp,
        "WhatsApp chat binding changed"
    );
    let (allocated, committed) = marks(&db)?;
    ensure!(
        (0..=allocated).contains(&cur.position) && (0..=cur.position).contains(&floor),
        "WhatsApp index reset"
    );
    let max = committed.max(cur.position);
    if max == floor {
        return Ok(false);
    }
    // Direct inbound stanza only. Skip group/control rows, outgoing copies and
    // rows from a different address. Do not fetch message text to classify it.
    let mut stmt = db.prepare(
        "SELECT Z_PK,ZSTANZAID FROM ZWAMESSAGE
        WHERE Z_PK>?1 AND Z_PK<=?2 AND ZCHATSESSION=?3 AND ZISFROMME=0 AND ZFROMJID=?4
        AND ZMESSAGEDATE>=?5 AND ZMESSAGETYPE NOT IN (10,12,14,59)
        AND length(ZSTANZAID) BETWEEN 1 AND 512 ORDER BY Z_PK LIMIT 129",
    )?;
    // Two writers can finish out of order. Keep an overlap smaller than the
    // receipt ring, bounded by the exact starting mark. Rows inside that
    // overlap are deduplicated by stanza ID. Never rewind after a deletion.
    let mut start = cur.position.saturating_sub(64).max(floor);
    loop {
        let hits = stmt
            .query_map(
                params![start, max, row, peer, since.saturating_sub(EPOCH)],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )?
            .collect::<rusqlite::Result<_>>()?;
        if cur.observe(max, hits) {
            return Ok(true);
        }
        if cur.position == max {
            return Ok(false);
        }
        ensure!(cur.position > start, "invalid WhatsApp page");
        start = cur.position;
    }
}
