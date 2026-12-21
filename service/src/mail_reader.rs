//! Dedicated local reader. No shell, model adapters, credentials, lifecycle
//! scripts, network listener or user-selected paths. Uses the user's Mail index.
use agent_wake::{
    events::Events,
    ipc::{self, Query, Reply},
    sources::{self, App, Source},
};
use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(test)]
mod mail_reader_tests;

fn home_dir() -> Result<PathBuf> {
    use std::{ffi::CStr, os::unix::ffi::OsStrExt};
    // SAFETY: this single-threaded program copies the result of getpwuid
    // immediately and does not consult HOME supplied by an external launcher.
    let path = unsafe {
        let user = libc::getpwuid(libc::geteuid());
        ensure!(!user.is_null() && !(*user).pw_dir.is_null(), "no home");
        PathBuf::from(std::ffi::OsStr::from_bytes(
            CStr::from_ptr((*user).pw_dir).to_bytes(),
        ))
    };
    path.canonicalize().map_err(Into::into)
}
fn available(home: &Path) -> Result<()> {
    let path = App::Mail.db(home);
    ensure!(
        path.canonicalize()? == path && path.symlink_metadata()?.is_file(),
        "unexpected mail index"
    );
    // Preserve the OS permission error before SQLite maps it to CANTOPEN.
    std::fs::File::open(&path)?;
    let db = sources::read_db(&path)?;
    sources::mark(&db, App::Mail)?;
    Ok(())
}
fn listen(home: &Path, stream: &mut UnixStream, mut q: Query) -> Result<()> {
    ensure!(
        q.source.app() == Some(App::Mail) && q.since >= 0 && q.cursor.position >= 0,
        "only Mail scopes permitted"
    );
    let mut norm = q.source.clone();
    if let Some(q) = &q.cursor.quiet {
        q.validate()?;
    }
    norm.normalize()?;
    ensure!(
        q.source == norm && !q.cursor.binding.is_empty(),
        "invalid Mail scope"
    );
    let quiet = match &q.source {
        Source::MailSet(s) => s.reconcile_seconds,
        _ => None,
    }
    .unwrap_or(30 * 86400);
    let mut initial = true;
    let mut settle = false;
    loop {
        let mut events = Events::new()?;
        events.readable(stream)?;
        q.source.subscribe(home, &q.cursor, &mut events)?;
        let before = q.cursor.clone();
        let hit = q.source.check(home, &mut q.cursor, q.since, false)?;
        if initial || hit || q.cursor != before {
            ipc::send(
                stream,
                &Reply::Snapshot {
                    cursor: Box::new(q.cursor.clone()),
                    hit,
                },
            )?;
            initial = false;
        }
        if hit {
            return Ok(());
        }
        // A whole page of newly available labels can be copies of rows
        // already seen in another folder. Drain it before blocking again
        // even when the high-water mark of the messages table did not move.
        if q.cursor.position > before.position
            || q.cursor.awaiting_labels.len() < before.awaiting_labels.len()
        {
            continue;
        }
        let timeout = if settle {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(u64::from(quiet))
        };
        settle = events.wait(timeout)?;
        // The requesting process closes the channel on expiry, cancellation,
        // handoff or exit. No second request can change a running selection.
        if ipc::ready(stream)? {
            return Ok(());
        }
        if settle {
            std::thread::sleep(Duration::from_millis(12));
        }
    }
}
fn main() -> Result<()> {
    let home = home_dir()?;
    let Some(arg) = std::env::args_os().nth(1) else {
        return Ok(());
    };
    let sock = PathBuf::from(arg);
    ensure!(
        sock.parent().and_then(Path::parent) == Some(Path::new("/private/tmp"))
            && sock.file_name() == Some("reader".as_ref()),
        "invalid local channel"
    );
    let mut stream = UnixStream::connect(&sock)?;
    let pid = ipc::identify(&stream, &home.join(".local/bin/agent-wake"))?;
    if let Err(e) = available(&home) {
        let response = if e
            .downcast_ref::<std::io::Error>()
            .is_some_and(|v| v.kind() == std::io::ErrorKind::PermissionDenied)
        {
            Reply::Denied
        } else {
            Reply::Unavailable
        };
        ipc::send(&mut stream, &response)?;
        // Stay alive for mutual process identification, even on denial.
        let _ = ipc::receive::<Option<String>>(&mut stream);
        return Ok(());
    }
    ipc::send(&mut stream, &Reply::ReadyQuiet)?;
    let id: Option<String> = ipc::receive(&mut stream)?;
    let Some(id) = id else { return Ok(()) };
    // Only the already registered observer may request its own filter.
    ensure!(
        uuid::Uuid::parse_str(&id)?.to_string() == id,
        "invalid observer ID"
    );
    let root = home.join("Library/Application Support/Agent Wake/pending");
    ensure!(root.canonicalize()? == root, "noncanonical state");
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let f = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join(&id))?;
    let m = f.metadata()?;
    // SAFETY: geteuid has no preconditions.
    ensure!(
        m.is_file()
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o077 == 0
            && m.nlink() == 1
            && m.len() <= 262144,
        "private record required"
    );
    let value: serde_json::Value = serde_json::from_reader(f.take(262145))?;
    ensure!(
        value["id"] == id
            && value["reader"] == pid
            && value["emitted"] == false
            && matches!(
                value["phase"].as_str(),
                Some("starting" | "armed" | "retrying")
            ),
        "inactive or mismatched observer"
    );
    let q = Query {
        source: serde_json::from_value(value["source"].clone())?,
        cursor: serde_json::from_value(value["cursor"].clone())?,
        since: value["since"].as_i64().context("missing lower bound")?,
    };
    if listen(&home, &mut stream, q).is_err() {
        ipc::send(&mut stream, &Reply::Unavailable)?;
    }
    Ok(())
}
