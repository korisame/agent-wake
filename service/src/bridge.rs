//! Connect only to our installed separately consented, read-only Mail process.
//! The process launches via Launch Services; no inherited stdio or model access.
use super::*;
use agent_wake::ipc::{self, Reply};
use std::os::unix::net::{UnixListener, UnixStream};

fn accept_within(listener: &UnixListener, timeout: Duration) -> Result<UnixStream> {
    listener.set_nonblocking(true)?;
    let accept_deadline = Instant::now() + timeout;
    loop {
        let ev = Events::new()?;
        ev.cancellation(libc::SIGTERM)?;
        ev.cancellation(libc::SIGINT)?;
        ev.readable(listener)?;
        ensure!(!listener::stopping(), "stopping");
        match listener.accept() {
            Ok((stream, _)) => return Ok(stream),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let remaining = accept_deadline.saturating_duration_since(Instant::now());
                ensure!(
                    !remaining.is_zero() && ev.wait(remaining)?,
                    "no reader response"
                );
            }
            Err(e) => return Err(e).context("Mail Reader connection"),
        }
    }
}

pub(crate) struct Peer {
    stream: UnixStream,
    initial: bool,
    pub labels: bool,
    pub quiet: bool,
}
impl Peer {
    pub fn start(home: &Path, id: Option<&str>) -> Result<Self> {
        ensure!(!listener::stopping(), "stopping");
        let bundle = ipc::reader(home);
        let exe = bundle.join(ipc::COMPONENT);
        ensure!(
            exe.is_file() && exe.canonicalize()? == exe,
            "Mail Reader not installed"
        );
        let dir = tempfile::Builder::new()
            .prefix("agent-wake-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/private/tmp")?;
        let socket = dir.path().join("reader");
        let listener = UnixListener::bind(&socket)?;
        let status = Command::new(deadline::path()?)
            .args(["-k", "2", "12", "/usr/bin/open", "-g", "-j", "-n"])
            .arg(bundle)
            .arg("--args")
            .arg(&socket)
            .output()?;
        ensure!(status.status.success(), "no reader response");
        let mut stream = accept_within(&listener, Duration::from_secs(14))?;
        // Darwin inherits O_NONBLOCK from the listening descriptor. Restore
        // bounded blocking I/O before reading even the first frame.
        stream.set_nonblocking(false)?;
        ipc::identify(&stream, &exe).context("verify Mail Reader process")?;
        let (labels, quiet) = match ipc::receive(&mut stream).context("Mail Reader handshake")? {
            Reply::Ready => (false, false),
            Reply::ReadyLabels => (true, false),
            Reply::ReadyQuiet => (true, true),
            Reply::Denied => {
                let _ = ipc::send(&mut stream, &None::<String>);
                bail!("Mail Reader lacks permission")
            }
            _ => bail!("Mail index unavailable"),
        };
        ipc::send(&mut stream, &id)?;
        Ok(Self {
            stream,
            initial: true,
            labels,
            quiet,
        })
    }
    pub fn observe(&mut self, ev: &Events, cur: &mut Cursor) -> Result<bool> {
        ensure!(
            self.labels || cur.stamp.is_empty(),
            "Mail Reader lacks label support"
        );
        ev.readable(&self.stream)?;
        if !self.initial && !ipc::ready(&self.stream)? {
            return Ok(false);
        }
        let Reply::Snapshot { cursor, hit } = ipc::receive(&mut self.stream)? else {
            bail!("Mail Reader unavailable")
        };
        let mut cursor = *cursor;
        // A pre-filter reader returns all matches. Preserve the original policy
        // and surface the degraded mode instead of losing a potentially useful event.
        if !self.quiet {
            ensure!(cursor.quiet.is_none(), "unexpected routine metadata");
            cursor.quiet = cur.quiet.clone();
        }
        match (&cur.quiet, &cursor.quiet) {
            (None, None) => {}
            (Some(prior), Some(next))
                if next.compatible(prior, cursor.matches.len())
                    && (prior == next || cursor.recent != cur.recent) => {}
            _ => bail!("invalid reader policy"),
        }
        ensure!(
            cursor.binding == cur.binding
                && cursor.stamp == cur.stamp
                && cursor.awaiting_labels.len() <= 512
                && cursor
                    .awaiting_labels
                    .iter()
                    .all(|n| *n > 0 && *n <= cursor.position)
                && cursor.position >= cur.position
                && cursor.matches.len() <= 128
                && cursor.recent.len() <= 128
                && cursor.matches.is_empty() != hit
                && cursor.matches.len() <= cursor.recent.len()
                && cursor.ending.is_none()
                && cursor
                    .recent
                    .iter()
                    .all(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()))
                && cursor.matches.windows(2).all(|pair| pair[0] < pair[1])
                && cursor
                    .awaiting_labels
                    .windows(2)
                    .all(|pair| pair[0] < pair[1])
                && (self.labels || cursor.awaiting_labels.is_empty())
                && cursor
                    .matches
                    .iter()
                    .all(|id| !cursor.awaiting_labels.contains(id))
                && (!hit
                    || (!cursor.matches.is_empty()
                        && cursor.matches.iter().all(|id| (*id > cur.position
                            || cur.awaiting_labels.contains(id))
                            && *id <= cursor.position))),
            "invalid reader cursor"
        );
        self.initial = false;
        *cur = cursor;
        Ok(hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(current: Cursor, proposed: Cursor, hit: bool, labels: bool) -> Result<bool> {
        snapshot(current, proposed, hit, labels, true)
    }
    fn snapshot(
        mut current: Cursor,
        proposed: Cursor,
        hit: bool,
        labels: bool,
        quiet: bool,
    ) -> Result<bool> {
        let (mut client, stream) = UnixStream::pair()?;
        ipc::send(
            &mut client,
            &Reply::Snapshot {
                cursor: Box::new(proposed),
                hit,
            },
        )?;
        let mut peer = Peer {
            stream,
            initial: true,
            labels,
            quiet,
        };
        let saved = current.clone();
        let result = peer.observe(&Events::new()?, &mut current);
        if result.is_err() {
            assert_eq!(saved, current);
        } else if !quiet {
            assert_eq!(saved.quiet, current.quiet);
        }
        result
    }

    #[test]
    fn no_reader_can_remove_rules_or_forge_a_quiet_cycle() -> Result<()> {
        let mut prior = Cursor {
            position: 2,
            binding: "scope".into(),
            ..Default::default()
        };
        let q = serde_json::json!({"rules":["a".repeat(64)],"skipped":0,"cycles":0,"recent":[]});
        prior.quiet = Some(serde_json::from_value(q)?);
        let mut next = prior.clone();
        next.quiet.as_mut().unwrap().record(1, 0);
        assert!(response(prior.clone(), next.clone(), false, true).is_err());
        next.position = 3;
        next.recent.push("e".repeat(64));
        assert!(!response(prior.clone(), next.clone(), false, true)?);
        next.quiet.as_mut().unwrap().skipped += 1;
        assert!(response(prior.clone(), next.clone(), false, true).is_err());
        next.quiet = None;
        next.matches = vec![3];
        assert!(response(prior.clone(), next.clone(), true, true).is_err());
        assert!(snapshot(prior, next, true, false, false)?);
        Ok(())
    }

    #[test]
    fn only_a_current_row_or_known_late_label_can_be_consumed() -> Result<()> {
        let prior = Cursor {
            position: 12,
            binding: "folder".into(),
            stamp: "labels".into(),
            awaiting_labels: vec![7],
            ..Default::default()
        };
        let mut late = prior.clone();
        late.awaiting_labels.clear();
        assert!(late.observe(12, vec![(7, "known".into())]));
        assert!(response(prior.clone(), late.clone(), true, true)?);
        assert!(response(prior.clone(), late.clone(), false, true).is_err());
        assert!(response(prior.clone(), late.clone(), true, false).is_err());
        for field in 0..7 {
            let mut bad = late.clone();
            match field {
                0 => bad.matches = vec![8],
                1 => bad.matches = vec![13],
                2 => bad.awaiting_labels = vec![7],
                3 => bad.recent = vec!["untrusted".into()],
                4 => bad.position = 11,
                5 => bad.binding = "unrelated".into(),
                _ => bad.stamp.clear(),
            }
            assert!(response(prior.clone(), bad, true, true).is_err());
        }
        let old = Cursor {
            position: 12,
            binding: "folder".into(),
            ..Default::default()
        };
        let mut new = old.clone();
        assert!(new.observe(19, vec![(13, "new".into())]));
        assert!(response(old, new, true, false)?);
        Ok(())
    }

    #[test]
    fn accept_within_handles_delayed_peer_eintr_and_timeout() -> Result<()> {
        use std::sync::mpsc;

        let dir = tempfile::tempdir_in("/private/tmp")?;
        let sock = dir.path().join("reader");
        let listener = UnixListener::bind(&sock)?;

        // Timeout with no peer fails cleanly.
        let err = accept_within(&listener, Duration::from_millis(60)).unwrap_err();
        assert_eq!(err.to_string(), "no reader response");

        crate::with_sigusr1_noop(|| -> Result<()> {
            let (tid_tx, tid_rx) = mpsc::channel::<usize>();
            let sock_peer = sock.clone();
            let accepter = std::thread::spawn(move || -> Result<UnixStream> {
                // SAFETY: pthread_self has no preconditions.
                tid_tx.send(unsafe { libc::pthread_self() } as usize)?;
                accept_within(&listener, Duration::from_secs(3))
            });

            let tid = tid_rx.recv_timeout(Duration::from_secs(2))? as libc::pthread_t;
            std::thread::sleep(Duration::from_millis(40));
            for _ in 0..3 {
                // SAFETY: accepter thread is alive in accept_within.
                let _ = unsafe { libc::pthread_kill(tid, libc::SIGUSR1) };
                std::thread::sleep(Duration::from_millis(25));
            }
            let client = UnixStream::connect(&sock_peer)?;
            let accepted = accepter.join().unwrap()?;
            drop(accepted);
            drop(client);
            Ok(())
        })
    }
}
