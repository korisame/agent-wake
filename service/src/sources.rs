use crate::events::Events;
use crate::mail::Folders;
use crate::mailset::MailSet;
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::os::unix::fs::MetadataExt;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, clap::Subcommand)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    /// A new macOS notification for one application. Metadata only, no sender or message guarantee.
    AppAlert(crate::alerts::Alert),
    /// Existing one-to-one chat in WhatsApp for Mac, identified by international number.
    Whatsapp {
        #[arg(
            long = "phone",
            value_name = "NUMBER",
            env = "AGENT_WAKE_WHATSAPP_PHONE",
            hide_env_values = true
        )]
        chat_key: String,
    },
    /// Exact Beeper Desktop account and conversation (numeric chat ID or Matrix room).
    Beeper {
        #[arg(long)]
        account: String,
        #[arg(long)]
        chat: String,
        #[arg(long)]
        sender: Option<String>,
    },
    /// New inbound messages in pending Beeper requests on one exact account.
    BeeperRequests {
        #[arg(long)]
        account: String,
    },
    /// Exact synced Mail folder. Require an exact sender or conversation ID.
    Mail {
        #[arg(long)]
        mailbox: i64,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        conversation: Option<i64>,
        #[arg(long)]
        subject: Option<String>,
    },
    /// One account, several folders. Match any exact sender, domain, conversation or subject fragment.
    MailSet(Box<MailSet>),
    /// Creation, change, replacement or deletion of one path.
    File { path: PathBuf },
    /// A new, complete line with a public marker in one append-only log.
    LogLine(crate::log_line::LogLine),
    /// A public HTTPS JSON endpoint polled at a bounded interval via curl.
    HttpJson(crate::http_json::HttpJson),
    /// A new, stable file in one folder when the final filename is unknown.
    Arrival(crate::arrival::Arrival),
    /// A new or changed non-empty regular file, after a quiet interval.
    Artifact {
        path: PathBuf,
        /// Require this exact size in bytes.
        #[arg(long, value_parser=clap::value_parser!(u64).range(1..))]
        bytes: Option<u64>,
        /// Read the stable file locally and require this trusted SHA-256 digest.
        #[arg(long)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
        /// Time without a change in file identity, size or modification time.
        #[arg(long, default_value_t=750, value_parser=clap::value_parser!(u32).range(50..=600_000))]
        quiet_ms: u32,
        /// Also consider the file already at this path on initial registration.
        #[arg(long)]
        existing: bool,
    },
    /// Next final response from one local agent. No prompt or reply text is retained.
    Turn(crate::turn::Turn),
    /// A public control appears after a human step in one browser tab. Read-only.
    Handoff(Box<crate::handoff::Handoff>),
    /// A stable increase in a public counter in one selected browser tab.
    WebBadge(Box<crate::web_badge::WebBadge>),
    /// A stable increase in one native window title, for example Telegram (3).
    WindowBadge(crate::web_badge::WindowBadge),
    /// One exit of an already running process of the current user. Does not report success.
    Process {
        #[arg(long)]
        pid: u32,
    },
    /// Local completion hook, triggered by emit with the watch ID.
    Signal { name: String },
    /// One manual return from the dashboard or CLI. A cue to recheck, never approval.
    CheckIn {
        /// Short local label for this step. Avoid names, secrets or account details.
        name: String,
    },
    /// An explicit Antigravity CLI quota sample on stdin. Use agy-sample to submit it.
    AgyUsage {
        /// Exact identifier returned by agy usage --json for a fractional quota.
        #[arg(long)]
        bucket: String,
        #[arg(long, default_value_t = 99, value_parser = clap::value_parser!(u8).range(1..=100))]
        percent: u8,
    },
    /// Threshold crossing in core usage snapshots recorded by one local Codex thread.
    CodexUsage {
        #[arg(long, env = "CODEX_THREAD_ID", hide_env_values = true)]
        thread: String,
        #[arg(long, default_value_t = 99, value_parser = clap::value_parser!(u8).range(1..=100))]
        percent: u8,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Cursor {
    pub position: i64,
    pub binding: String,
    pub stamp: String,
    pub last: Option<String>,
    #[serde(default)]
    pub recent: Vec<String>,
    #[serde(default)]
    pub matches: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_position: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub poll_matches: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<crate::web_badge::Reading>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaiting_labels: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<Box<crate::requests::Checkpoint>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet: Option<Box<crate::quiet::Quiet>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<crate::turn::Ending>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<Box<crate::http_json::Checkpoint>>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, ValueEnum)]
pub enum App {
    Beeper,
    Mail,
}

impl App {
    pub fn db(self, home: &Path) -> PathBuf {
        home.join(match self {
            Self::Beeper => "Library/Application Support/BeeperTexts/index.db",
            Self::Mail => "Library/Mail/V10/MailData/Envelope Index",
        })
    }
}
pub fn valid_check_in(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || b"_-".contains(&x))
}
pub fn valid_bucket(value: &str) -> bool {
    (1..=96).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
pub fn read_db(p: &Path) -> Result<Connection> {
    let m = p.symlink_metadata()?;
    // macOS may alias /var to /private/var. Resolve the parent once and
    // prohibit following a substituted final component during SQLite open.
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o022 == 0,
        "unsafe local database"
    );
    let path = p
        .parent()
        .context("missing database directory")?
        .canonicalize()?
        .join(p.file_name().context("missing database filename")?);
    let c = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    c.busy_timeout(Duration::from_secs(2))?;
    c.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    Ok(c)
}
pub fn mark(c: &Connection, app: App) -> Result<i64> {
    let sql = match app {
        App::Beeper => "SELECT coalesce(max(id),0) FROM mx_room_messages",
        App::Mail if c.table_exists(None, "sqlite_sequence")? => {
            "SELECT max(coalesce((SELECT seq FROM sqlite_sequence WHERE name='messages'),0),coalesce(max(rowid),0)) FROM messages"
        }
        App::Mail => "SELECT coalesce(max(rowid),0) FROM messages",
    };
    Ok(c.query_row(sql, [], |r| r.get(0))?)
}
fn beeper_poll_mark(c: &Connection) -> Result<Option<i64>> {
    if !c.table_exists(None, "mx_poll_responses")? {
        return Ok(None);
    }
    let mark: i64 = c.query_row(
        r#"SELECT coalesce(max("order"), 0) FROM mx_poll_responses"#,
        [],
        |r| r.get(0),
    )?;
    Ok(Some(mark))
}
pub(crate) fn fingerprint(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}
pub(crate) fn file_stamp(m: &fs::Metadata, verify: bool) -> String {
    let mut stamp = format!(
        "{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec()
    );
    if verify {
        stamp.push_str(&format!(":{}:{}", m.ctime(), m.ctime_nsec()));
    }
    stamp
}
fn fingerprint_file(path: &Path, verify: bool) -> Result<(String, u64)> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(m.is_file(), "only regular files supported");
            Ok((file_stamp(&m, verify), m.len()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(("absent".into(), 0)),
        Err(e) => Err(e.into()),
    }
}
impl Source {
    fn needs_digest(&self) -> bool {
        matches!(
            self,
            Self::Artifact {
                sha256: Some(_),
                ..
            }
        )
    }
    /// Recheck that the directory entry still names the observed artifact.
    pub fn same_artifact(&self, cursor: &Cursor) -> Result<bool> {
        if let Self::Arrival(rule) = self {
            rule.resolve(cursor)?;
            return Ok(true);
        }
        let Self::Artifact { path, .. } = self else {
            return Ok(true);
        };
        Ok(fingerprint_file(path, self.needs_digest())?.0 == cursor.stamp)
    }
    /// Hash only the observed length, outside the shared listener and state lock.
    pub fn verify_digest(
        &self,
        cursor: &Cursor,
        mut cancelled: impl FnMut() -> Result<bool>,
    ) -> Result<bool> {
        use std::{io::Read, os::unix::fs::OpenOptionsExt};
        let Self::Artifact {
            path,
            sha256: Some(expected),
            ..
        } = self
        else {
            return Ok(true);
        };
        let mut file = match fs::File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        let start = file.metadata()?;
        if !start.is_file() || file_stamp(&start, true) != cursor.stamp {
            return Ok(false);
        }
        let mut remaining = start.len();
        let mut digest = Sha256::new();
        let mut block = vec![0_u8; 256 * 1024];
        while remaining != 0 {
            if cancelled()? {
                return Ok(false);
            }
            let size = remaining.min(block.len() as u64) as usize;
            match file.read_exact(&mut block[..size]) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
                Err(e) => return Err(e.into()),
            }
            digest.update(&block[..size]);
            remaining -= size as u64;
        }
        Ok(hex::encode(digest.finalize()) == *expected
            && file_stamp(&file.metadata()?, true) == cursor.stamp
            && self.same_artifact(cursor)?)
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Signal { .. } => "signal",
            Self::CheckIn { .. } => "check_in",
            Self::AppAlert(_) => "app_alert",
            Self::Whatsapp { .. } => "whatsapp",
            Self::File { .. } => "file",
            Self::LogLine(_) => "log_line",
            Self::HttpJson(_) => "http_json",
            Self::Artifact { .. } => "artifact",
            Self::Arrival(_) => "arrival",
            Self::Turn(_) => "turn",
            Self::Handoff(_) => "handoff",
            Self::WebBadge(_) => "web_badge",
            Self::WindowBadge(_) => "window_badge",
            Self::Process { .. } => "process",
            Self::Mail { .. } | Self::MailSet(_) => "mail",
            Self::Beeper { .. } => "beeper",
            Self::BeeperRequests { .. } => "beeper_requests",
            Self::CodexUsage { .. } => "codex_usage",
            Self::AgyUsage { .. } => "agy_usage",
        }
    }
    pub fn messages(&self) -> bool {
        self.app().is_some() || matches!(self, Self::Whatsapp { .. })
    }
    pub fn counter_pid(&self) -> Option<u32> {
        match self {
            Self::WebBadge(rule) => Some(rule.pid),
            Self::WindowBadge(rule) => Some(rule.pid),
            _ => None,
        }
    }
    /// SQLite WAL writes can wake a kqueue just before the commit is visible.
    pub fn sqlite(&self) -> bool {
        self.messages()
            || matches!(self, Self::AppAlert(_))
            || matches!(self, Self::Turn(t) if matches!(t.harness, crate::turn::Harness::Hermes | crate::turn::Harness::Opencode))
    }
    pub fn app(&self) -> Option<App> {
        match self {
            Self::Beeper { .. } | Self::BeeperRequests { .. } => Some(App::Beeper),
            Self::Mail { .. } | Self::MailSet(_) => Some(App::Mail),
            _ => None,
        }
    }
    pub fn normalize(&mut self) -> Result<()> {
        if let Self::Artifact {
            sha256: Some(value),
            ..
        } = self
        {
            ensure!(
                value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()),
                "expected a 64-digit SHA-256 hex digest"
            );
            value.make_ascii_lowercase();
        }
        match self {
            Self::MailSet(filter) => filter.normalize()?,
            Self::Arrival(rule) => rule.normalize()?,
            Self::LogLine(rule) => rule.normalize()?,
            Self::HttpJson(rule) => rule.normalize()?,
            Self::AppAlert(alert) => alert.normalize()?,
            Self::Whatsapp { chat_key } => crate::whatsapp::normalize(chat_key)?,
            Self::BeeperRequests { account } => crate::requests::validate(account)?,
            Self::Handoff(rule) => rule.normalize()?,
            Self::WebBadge(rule) => rule.normalize()?,
            Self::WindowBadge(rule) => rule.normalize()?,
            Self::Turn(turn) => turn.normalize()?,
            Self::Process { pid } => {
                ensure!((2..=i32::MAX as u32).contains(pid), "invalid process ID")
            }
            Self::CodexUsage { thread, percent } => crate::usage::validate(thread, *percent)?,
            Self::AgyUsage { bucket, percent } => ensure!(
                valid_bucket(bucket) && (1..=100).contains(percent),
                "invalid quota bucket or percentage"
            ),
            Self::CheckIn { name } => ensure!(valid_check_in(name), "invalid check-in label"),
            Self::Signal { name } => ensure!(
                !name.is_empty()
                    && name.len() <= 96
                    && name
                        .bytes()
                        .all(|x| x.is_ascii_alphanumeric() || b"._-".contains(&x)),
                "invalid signal name"
            ),
            Self::File { path } | Self::Artifact { path, .. } => {
                let absolute = std::path::absolute(&path)?;
                *path = absolute
                    .parent()
                    .context("parent required")?
                    .canonicalize()?
                    .join(absolute.file_name().context("file required")?);
            }
            Self::Beeper {
                account,
                chat,
                sender,
            } => ensure!(
                !account.is_empty()
                    && !chat.is_empty()
                    && sender.as_ref().is_none_or(|s| !s.is_empty()),
                "empty filter"
            ),
            Self::Mail {
                mailbox,
                from,
                conversation,
                subject,
            } => {
                if let Some(addr) = from {
                    *addr = addr.trim().to_ascii_lowercase();
                    ensure!(
                        addr.contains('@') && !addr.contains(' '),
                        "exact sender required"
                    );
                }
                ensure!(
                    *mailbox > 0
                        && (from.is_some() || conversation.is_some())
                        && conversation != &Some(0)
                        && subject.as_ref().is_none_or(|s| !s.trim().is_empty()),
                    "exact mailbox and sender or conversation required"
                );
            }
        }
        Ok(())
    }
    pub fn subscribe(&self, home: &Path, cur: &Cursor, ev: &mut Events) -> Result<()> {
        ensure!(
            !matches!(self, Self::Arrival(_)),
            "arrival requires a folder reader"
        );
        if let Self::AppAlert(_) = self {
            let p = crate::alerts::path(home);
            ev.optional(&p)?;
            return ev.optional(&p.with_file_name("db-wal"));
        }
        if let Self::Whatsapp { .. } = self {
            let p = crate::whatsapp::path(home);
            ev.optional(&p)?;
            return ev.optional(&p.with_file_name("ChatStorage.sqlite-wal"));
        }
        ensure!(
            !matches!(self, Self::Handoff(_)) && self.counter_pid().is_none(),
            "display source requires its original reader"
        );
        if let Self::Turn(turn) = self {
            return turn.subscribe(home, cur, ev);
        }
        if let Self::Process { pid } = self {
            return crate::process::subscribe(*pid, cur, ev);
        }
        if let Self::CodexUsage { thread, .. } = self {
            ev.optional(&crate::usage::path(home, thread, &cur.binding)?)?;
        }
        if let Self::LogLine(rule) = self {
            ev.optional(&rule.path)?;
        }
        if let Self::File { path } | Self::Artifact { path, .. } = self {
            ev.optional(path)?;
        }
        if let Some(app) = self.app() {
            let p = app.db(home);
            ev.optional(&p)?;
            ev.optional(&p.with_file_name(if app == App::Mail {
                "Envelope Index-wal"
            } else {
                "index.db-wal"
            }))?;
        }
        Ok(())
    }
    pub fn snapshot(&self, home: &Path, after: Option<i64>) -> Result<Cursor> {
        if let Self::LogLine(rule) = self {
            return rule.snapshot();
        }
        if let Self::HttpJson(rule) = self {
            return rule.snapshot();
        }
        if let Self::Arrival(rule) = self {
            return rule.snapshot();
        }
        if let Self::AppAlert(alert) = self {
            return alert.snapshot(home);
        }
        if let Self::Whatsapp { chat_key } = self {
            return crate::whatsapp::snapshot(home, chat_key, after);
        }
        if let Some(pid) = self.counter_pid() {
            return crate::process::snapshot(pid);
        }
        if let Self::Handoff(rule) = self {
            return crate::process::snapshot(rule.pid);
        }
        if let Self::Turn(turn) = self {
            return turn.snapshot(home);
        }
        if let Self::Process { pid } = self {
            return crate::process::snapshot(*pid);
        }
        if let Self::CodexUsage { thread, percent } = self {
            return crate::usage::snapshot(home, thread, *percent);
        }
        if let Self::File { path } | Self::Artifact { path, .. } = self {
            let (stamp, _) = fingerprint_file(path, self.needs_digest())?;
            return Ok(Cursor {
                stamp: if matches!(self, Self::Artifact { existing: true, .. }) {
                    String::new()
                } else {
                    stamp
                },
                ..Default::default()
            });
        }
        let Some(app) = self.app() else {
            return Ok(Cursor::default());
        };
        let db = read_db(&app.db(home))?;
        db.execute_batch("BEGIN")?;
        let (binding, stamp) = match self {
            Self::BeeperRequests { account } => {
                return crate::requests::snapshot(&db, account, after);
            }
            Self::MailSet(_) | Self::Mail { .. } => {
                let folders = Folders::bind(&db, self)?;
                (folders.binding, folders.stamp)
            }
            Self::Beeper { account, chat, .. } => {
                let room:String=db.query_row("SELECT threadID FROM threads WHERE accountID=?1 AND (threadID=?2 OR (rowid=?2 AND CAST(rowid AS TEXT)=?2)) LIMIT 1",params![account,chat],|r|r.get(0)).context("chat/account mismatch")?;
                (room, String::new())
            }
            _ => unreachable!(),
        };
        let max = mark(&db, app)?;
        let position = after.unwrap_or(max);
        ensure!((0..=max).contains(&position), "invalid cursor");
        let poll_position = if matches!(self, Self::Beeper { .. }) {
            beeper_poll_mark(&db)?
        } else {
            None
        };
        Ok(Cursor {
            position,
            binding,
            stamp,
            poll_position,
            ..Default::default()
        })
    }
    /// For an artifact this identifies a candidate, not proof of stability.
    /// The listener must hold the candidate in memory until its quiet deadline.
    pub fn check(&self, home: &Path, cur: &mut Cursor, since: i64, emitted: bool) -> Result<bool> {
        match self {
            Self::Signal { .. } | Self::CheckIn { .. } | Self::AgyUsage { .. } => Ok(emitted),
            Self::AppAlert(alert) => alert.check(home, cur, since),
            Self::LogLine(rule) => rule.check(cur),
            Self::HttpJson(rule) => rule.check(cur),
            Self::Whatsapp { chat_key } => crate::whatsapp::check(home, chat_key, cur, since),
            Self::Turn(turn) => turn.check(home, cur),
            Self::Process { pid } => crate::process::departed(*pid, cur),
            Self::CodexUsage { thread, percent } => {
                crate::usage::check(home, thread, *percent, cur)
            }
            Self::File { path } | Self::Artifact { path, .. } => {
                let (s, len) = fingerprint_file(path, self.needs_digest())?;
                if let Self::Artifact { bytes, .. } = self
                    && (len == 0 || bytes.is_some_and(|n| len != n))
                {
                    return Ok(false);
                }
                let changed = s != cur.stamp;
                cur.stamp = s;
                Ok(changed)
            }
            _ => {
                let app = self.app().context("missing source")?;
                let db = read_db(&app.db(home))?;
                db.execute_batch("BEGIN")?;
                let mark = mark(&db, app)?;
                ensure!(mark >= cur.position, "source index reset");
                match self {
                    Self::BeeperRequests { account } => {
                        crate::requests::check(&db, account, cur, mark, since)
                    }
                    Self::Beeper {
                        account,
                        chat,
                        sender,
                    } => {
                        let bound:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM threads WHERE accountID=?1 AND threadID=?2 AND (threadID=?3 OR CAST(rowid AS TEXT)=?3))",params![account,cur.binding,chat],|r|r.get(0))?;
                        ensure!(bound, "chat binding changed");
                        let msg_hit = if mark > cur.position {
                            let mut hits = vec![];
                            let mut stmt=db.prepare("SELECT id,eventID FROM mx_room_messages NOT INDEXED
                             WHERE id>?1 AND roomID=?2 AND isSentByMe=0 AND isDeleted=0 AND isDetached=0
                             AND timestamp>=?3 AND (?4 IS NULL OR senderContactID=?4)
                             AND type NOT IN ('HIDDEN','MEMBERSHIP','REACTION','NOTICE','REDACTION','TYPING','READ_RECEIPT')
                             ORDER BY id ASC LIMIT 129")?;
                            let mut rows = stmt.query(params![
                                cur.position,
                                cur.binding,
                                since.saturating_mul(1000),
                                sender
                            ])?;
                            while let Some(row) = rows.next()? {
                                hits.push((row.get(0)?, row.get(1)?));
                            }
                            cur.observe(mark, hits)
                        } else {
                            false
                        };
                        let poll_hit = if let Some(last_poll) = cur.poll_position
                            && let Some(poll_mark) = beeper_poll_mark(&db)?
                        {
                            ensure!(poll_mark >= last_poll, "source poll index reset");
                            if poll_mark > last_poll {
                                let mut stmt = db.prepare(
                                    r#"SELECT "order", responseID, rowid FROM mx_poll_responses NOT INDEXED
                                     WHERE "order">?1 AND roomID=?2 AND isSentByMe=0 AND isDeleted=0
                                     AND timestamp>=?3 AND (?4 IS NULL OR senderID=?4)
                                     ORDER BY "order" ASC LIMIT 129"#,
                                )?;
                                let mut rows = stmt.query(params![
                                    last_poll,
                                    cur.binding,
                                    since.saturating_mul(1000),
                                    sender
                                ])?;
                                let mut poll_hits = vec![];
                                while let Some(row) = rows.next()? {
                                    poll_hits.push((row.get(0)?, row.get(1)?, row.get(2)?));
                                }
                                cur.observe_polls(poll_mark, poll_hits)
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        Ok(msg_hit || poll_hit)
                    }
                    Self::Mail { .. } | Self::MailSet(_) => {
                        Folders::bind(&db, self)?.check(&db, self, cur, mark, since)
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
}
impl Cursor {
    // One wake covers a burst. Preserve distinct IDs even if the latest row
    // is a copy of an earlier message in another synced folder.
    pub fn observe(&mut self, mark: i64, hits: Vec<(i64, String)>) -> bool {
        if self.recent.is_empty()
            && let Some(last) = &self.last
        {
            self.recent.push(last.clone());
        }
        let mut fresh = vec![];
        // A full page must not move past unseen rows. Further pages are read
        // after rearm or the next state transition when a page was all copies.
        let position = if hits.len() > 128 { hits[127].0 } else { mark };
        for (row, key) in hits.into_iter().take(128) {
            let hash = fingerprint(&key);
            if self.recent.contains(&hash) {
                continue;
            }
            self.last = Some(hash.clone());
            self.recent.push(hash);
            fresh.push(row);
        }
        let old = self.recent.len().saturating_sub(128);
        self.recent.drain(..old);
        self.position = position;
        if fresh.is_empty() {
            return false;
        }
        self.matches = fresh;
        true
    }
    pub fn observe_polls(&mut self, poll_mark: i64, hits: Vec<(i64, String, i64)>) -> bool {
        if self.recent.is_empty()
            && let Some(last) = &self.last
        {
            self.recent.push(last.clone());
        }
        let mut fresh = vec![];
        let next_pos = if hits.len() > 128 {
            hits[127].0
        } else {
            poll_mark
        };
        for (order, response_id, rowid) in hits.into_iter().take(128) {
            let hash = fingerprint(&format!("poll:{response_id}:{order}"));
            if self.recent.contains(&hash) {
                continue;
            }
            self.last = Some(hash.clone());
            self.recent.push(hash);
            fresh.push(rowid);
        }
        let old = self.recent.len().saturating_sub(128);
        self.recent.drain(..old);
        self.poll_position = Some(next_pos);
        if fresh.is_empty() {
            return false;
        }
        self.poll_matches = fresh;
        true
    }
}
