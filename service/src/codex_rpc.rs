//! Single-use local Codex App Server. No listener, transcript files or
//! approval overrides. Only request/response data needed for this wake lives here.
use crate::*;
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

const FRAME: usize = 8 * 1024 * 1024;
const TOTAL: usize = 64 * 1024 * 1024;

fn nonblocking(pipe: &impl AsRawFd) -> io::Result<()> {
    let fd = pipe.as_raw_fd();
    // SAFETY: this is our live end of a new anonymous pipe. F_GETFL takes
    // no arguments and F_SETFL takes an integer status mask.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) struct Rpc {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    end: Instant,
    left: usize,
    cancel_on_stop: bool,
    #[cfg(test)]
    stop_flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    #[cfg(test)]
    stop_pipe: Option<std::sync::Arc<std::os::unix::net::UnixStream>>,
}

impl Rpc {
    pub fn open(home: &Path, cwd: &Path) -> Result<Self> {
        Self::open_program(&dispatch::codex_path(home)?, home, cwd)
    }
    pub(crate) fn open_program(program: &Path, home: &Path, cwd: &Path) -> Result<Self> {
        let config = home.join(".codex");
        let mut child = Command::new(program)
            .current_dir(cwd)
            .env("CODEX_HOME", &config)
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CODEX_SESSION_ID")
            .env_remove("CODEX_APP_TOOLS_PIPE_PATH")
            .env_remove("CODEX_TOOL_CALL_ID")
            .args(["app-server", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut rpc = Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().context("missing Codex output")?),
            child,
            end: Instant::now() + Duration::from_secs(30),
            left: TOTAL,
            cancel_on_stop: true,
            #[cfg(test)]
            stop_flag: None,
            #[cfg(test)]
            stop_pipe: None,
        };
        nonblocking(rpc.input.as_ref().context("missing Codex input")?)?;
        nonblocking(rpc.output.get_ref())?;
        rpc.write(&json!({"id":1,"method":"initialize","params":{
            "clientInfo":{"name":"agent_wake","title":"Agent Wake","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }}))?;
        let init = rpc.response(1)?;
        let actual = init["result"]["codexHome"]
            .as_str()
            .context("missing Codex home")?;
        ensure!(
            Path::new(actual).canonicalize()? == config.canonicalize()?,
            "wrong Codex home"
        );
        rpc.write(&json!({"method":"initialized"}))?;
        Ok(rpc)
    }
    pub fn allow_turn(&mut self, end: Instant) {
        self.end = end;
    }
    /// Once committing submission bytes are about to be written, never abort
    /// the in-flight turn on a graceful stop signal.
    pub fn begin_submission(&mut self) {
        self.cancel_on_stop = false;
    }
    fn stopping(&self) -> bool {
        if !self.cancel_on_stop {
            return false;
        }
        #[cfg(test)]
        if let Some(flag) = &self.stop_flag {
            return flag.load(std::sync::atomic::Ordering::Relaxed);
        }
        listener::stopping()
    }
    fn register_stop(
        &self,
        ready: &Events,
    ) -> Result<Option<std::sync::Arc<std::os::unix::net::UnixStream>>> {
        if !self.cancel_on_stop {
            return Ok(None);
        }
        ready.cancellation(libc::SIGTERM)?;
        ready.cancellation(libc::SIGINT)?;
        #[cfg(test)]
        let stop_rx = self.stop_pipe.clone().or_else(listener::stop_signal);
        #[cfg(not(test))]
        let stop_rx = listener::stop_signal();
        if let Some(ref rx) = stop_rx {
            ready.readable(rx)?;
        }
        Ok(stop_rx)
    }
    pub fn write(&mut self, data: &Value) -> Result<()> {
        ensure!(!self.stopping(), "stopping");
        let mut bytes = serde_json::to_vec(data)?;
        ensure!(bytes.len() <= 16 * 1024, "oversized request");
        bytes.push(b'\n');
        self.end
            .checked_duration_since(Instant::now())
            .context("Codex deadline")?;
        ensure!(self.input.is_some(), "closed Codex input");
        let mut written = 0;
        while written < bytes.len() {
            ensure!(!self.stopping(), "stopping");
            let result = self
                .input
                .as_mut()
                .context("closed Codex input")?
                .write(&bytes[written..]);
            match result {
                Ok(0) => bail!("closed Codex input"),
                Ok(n) => written += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let time = self
                        .end
                        .checked_duration_since(Instant::now())
                        .context("Codex deadline")?;
                    let ready = Events::new()?;
                    let _stop = self.register_stop(&ready)?;
                    ready.writable(self.input.as_ref().context("closed Codex input")?)?;
                    ensure!(!self.stopping(), "stopping");
                    ensure!(ready.wait(time)?, "Codex deadline");
                    ensure!(!self.stopping(), "stopping");
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
    // A partial frame must not disable the deadline. Arm the pipe only when
    // the buffered bytes have been consumed. Never log the JSON stream.
    fn frame(&mut self) -> Result<Value> {
        let mut line = Vec::new();
        loop {
            ensure!(!self.stopping(), "stopping");
            let time = self
                .end
                .checked_duration_since(Instant::now())
                .context("Codex deadline")?;
            if self.output.buffer().is_empty() {
                let ready = Events::new()?;
                let _stop = self.register_stop(&ready)?;
                ready.readable(self.output.get_ref())?;
                ensure!(!self.stopping(), "stopping");
                ensure!(ready.wait(time)?, "Codex deadline");
                ensure!(!self.stopping(), "stopping");
            }
            let buf = match self.output.fill_buf() {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                result => result?,
            };
            ensure!(!buf.is_empty(), "Codex stream closed");
            let cut = buf.iter().position(|&b| b == b'\n');
            let n = cut.map_or(buf.len(), |i| i + 1);
            ensure!(
                line.len() + n <= FRAME && n <= self.left,
                "Codex response limit"
            );
            self.left -= n;
            line.extend_from_slice(&buf[..n]);
            self.output.consume(n);
            if cut.is_some() {
                return Ok(serde_json::from_slice(&line)?);
            }
        }
    }
    pub fn read(&mut self) -> Result<Value> {
        loop {
            let v = self.frame()?;
            if !v["method"].is_string() || v["id"].is_null() {
                return Ok(v);
            }
            // Never authorize requests on behalf of the user. Match only
            // server-request ids, even if they reuse a local request number.
            ensure!(v["id"].is_number() || v["id"].is_string(), "bad request ID");
            self.write(&json!({"id":v["id"],"error":{"code":-32601,"message":"No interactive client attached"}}))?;
        }
    }
    pub fn response(&mut self, id: u32) -> Result<Value> {
        loop {
            let msg = self.read()?;
            if msg["id"] == id {
                return Ok(msg);
            }
        }
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        // EOF asks only the server we spawned to release its own session.
        self.input.take();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if self.child.try_wait().is_ok_and(|s| s.is_some()) {
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let registered = Events::new().and_then(|e| {
                e.process(self.child.id() as usize)?;
                Ok(e)
            });
            // Subscribe before re-checking try_wait so a child exiting in the
            // gap cannot stall Drop for the full 3-second grace period.
            if self.child.try_wait().is_ok_and(|s| s.is_some()) {
                return;
            }
            if let Ok(e) = registered {
                // Events::wait returns Ok(true) on EINTR (e.g. SIGTERM). Keep
                // waiting until the child exits or the 3s grace deadline elapses.
                match e.wait(remaining) {
                    Ok(false) => break,
                    Ok(true) => continue,
                    Err(_) => {}
                }
            }
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
        if !self.child.try_wait().is_ok_and(|s| s.is_some()) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn echo() -> Result<Rpc> {
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = child.stdin.take().context("missing stdin")?;
        let output = child.stdout.take().context("missing stdout")?;
        nonblocking(&input)?;
        nonblocking(&output)?;
        Ok(Rpc {
            child,
            input: Some(input),
            output: BufReader::new(output),
            end: Instant::now() + Duration::from_secs(3),
            left: TOTAL,
            cancel_on_stop: true,
            stop_flag: None,
            stop_pipe: None,
        })
    }

    #[test]
    fn partial_response_does_not_hang_the_watcher() -> Result<()> {
        let mut peer = echo()?;
        peer.end = Instant::now() + Duration::from_millis(100);
        peer.input.as_mut().unwrap().write_all(b"{")?;
        let err = peer.read().unwrap_err();
        assert_eq!(err.to_string(), "Codex deadline");
        Ok(())
    }

    #[test]
    fn refuses_approval_requests_and_caps_the_stream() -> Result<()> {
        let mut peer = echo()?;
        peer.write(&json!({"id":3,"method":"item/commandExecution/requestApproval","params":{}}))?;
        let response = peer.read()?;
        assert_eq!(response["error"]["code"], -32601);
        assert!(response.get("result").is_none());
        peer.left = 2;
        peer.write(&json!({"id":3}))?;
        assert_eq!(peer.read().unwrap_err().to_string(), "Codex response limit");
        Ok(())
    }

    #[test]
    fn write_handles_full_nonblocking_pipe_and_respects_deadline() -> Result<()> {
        // Fill a nonblocking pipe whose child never reads and verify write
        // waits on EVFILT_WRITE until self.end rather than failing with WouldBlock.
        let mut sleeper = Command::new("/bin/sleep")
            .arg("5")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = sleeper.stdin.take().context("missing stdin")?;
        let output = sleeper.stdout.take().context("missing stdout")?;
        nonblocking(&input)?;
        nonblocking(&output)?;
        let mut stuck = Rpc {
            child: sleeper,
            input: Some(input),
            output: BufReader::new(output),
            end: Instant::now() + Duration::from_millis(120),
            left: TOTAL,
            cancel_on_stop: true,
            stop_flag: None,
            stop_pipe: None,
        };
        let payload = json!({"id":1,"pad":"x".repeat(12 * 1024)});
        let mut timed_out = false;
        for _ in 0..32 {
            match stuck.write(&payload) {
                Ok(()) => {}
                Err(e) => {
                    assert_eq!(e.to_string(), "Codex deadline");
                    timed_out = true;
                    break;
                }
            }
        }
        assert!(timed_out, "pipe never filled to trigger WouldBlock wait");
        drop(stuck);

        // With a draining reader, writing well over the macOS pipe buffer
        // succeeds cleanly across frames without WouldBlock errors.
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = child.stdin.take().context("missing stdin")?;
        let mut stdout = child.stdout.take().context("missing stdout")?;
        nonblocking(&input)?;
        let reader = std::thread::spawn(move || -> Result<usize> {
            use std::io::Read;
            std::thread::sleep(Duration::from_millis(40));
            let mut total = 0;
            let mut buf = [0u8; 4096];
            loop {
                let n = stdout.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                total += n;
            }
            Ok(total)
        });
        let dummy = File::open("/dev/null")?;
        // Spawn a second short-lived handle only to satisfy Rpc::output type.
        let mut sink = Command::new("/bin/cat")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let sink_out = sink.stdout.take().context("missing stdout")?;
        drop(dummy);
        let mut peer = Rpc {
            child,
            input: Some(input),
            output: BufReader::new(sink_out),
            end: Instant::now() + Duration::from_secs(5),
            left: TOTAL,
            cancel_on_stop: true,
            stop_flag: None,
            stop_pipe: None,
        };
        let frame = json!({"id":1,"pad":"y".repeat(12 * 1024)});
        let frame_len = serde_json::to_vec(&frame)?.len() + 1;
        for _ in 0..10 {
            peer.write(&frame)?;
        }
        peer.input.take();
        assert_eq!(reader.join().unwrap()?, frame_len * 10);
        let _ = sink.wait();
        Ok(())
    }

    #[test]
    fn write_refuses_expired_deadline_without_sending_bytes() -> Result<()> {
        let mut peer = echo()?;
        peer.end = Instant::now() - Duration::from_secs(1);
        let err = peer
            .write(&json!({"id":1,"method":"turn/start"}))
            .unwrap_err();
        assert_eq!(err.to_string(), "Codex deadline");
        peer.input.take();
        peer.end = Instant::now() + Duration::from_secs(2);
        let read_err = peer.read().unwrap_err();
        assert_eq!(read_err.to_string(), "Codex stream closed");
        Ok(())
    }

    #[test]
    fn read_handles_explicit_null_id_and_method_fields() -> Result<()> {
        let mut peer = echo()?;
        peer.write(&json!({"method":"item/updated","id":null,"params":{}}))?;
        let note = peer.read()?;
        assert_eq!(note["method"], "item/updated");
        assert!(note["id"].is_null());
        peer.write(&json!({"id":3,"method":null,"result":{"ok":true}}))?;
        let resp = peer.response(3)?;
        assert_eq!(resp["result"]["ok"], true);
        Ok(())
    }

    #[test]
    fn drop_waits_for_graceful_exit_despite_eintr() -> Result<()> {
        use std::sync::mpsc;

        let tmp = tempfile::tempdir()?;
        let marker = tmp.path().join("clean-exit");
        let marker_arg = marker.clone();

        crate::with_sigusr1_noop(|| -> Result<()> {
            let (tid_tx, tid_rx) = mpsc::channel::<usize>();
            let (dropping_tx, dropping_rx) = mpsc::channel::<()>();
            let handle = std::thread::spawn(move || -> Result<()> {
                // SAFETY: pthread_self has no preconditions.
                let tid = unsafe { libc::pthread_self() } as usize;
                tid_tx.send(tid)?;
                let mut child = Command::new("/bin/sh")
                    .args([
                        "-c",
                        "cat >/dev/null; sleep 0.35; touch \"$1\"; exit 0",
                        "graceful",
                    ])
                    .arg(&marker_arg)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()?;
                let input = child.stdin.take().context("missing stdin")?;
                let output = child.stdout.take().context("missing stdout")?;
                nonblocking(&input)?;
                nonblocking(&output)?;
                let rpc = Rpc {
                    child,
                    input: Some(input),
                    output: BufReader::new(output),
                    end: Instant::now() + Duration::from_secs(5),
                    left: TOTAL,
                    cancel_on_stop: true,
                    stop_flag: None,
                    stop_pipe: None,
                };
                dropping_tx.send(())?;
                drop(rpc);
                Ok(())
            });

            let tid = tid_rx.recv_timeout(Duration::from_secs(3))? as libc::pthread_t;
            dropping_rx.recv_timeout(Duration::from_secs(3))?;
            std::thread::sleep(Duration::from_millis(50));
            for _ in 0..3 {
                // SAFETY: thread is still alive inside Rpc::drop or exiting; ESRCH
                // is ignored if it already exited.
                let _ = unsafe { libc::pthread_kill(tid, libc::SIGUSR1) };
                std::thread::sleep(Duration::from_millis(30));
            }
            handle.join().unwrap()?;
            Ok(())
        })?;
        assert!(
            marker.exists(),
            "Rpc::drop SIGKILLed child prematurely on EINTR instead of waiting up to 3s"
        );
        Ok(())
    }

    #[test]
    fn drop_reaps_immediately_exiting_child_without_waiting_grace_period() -> Result<()> {
        for _ in 0..8 {
            let peer = echo()?;
            let started = Instant::now();
            drop(peer);
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "Rpc::drop stalled on fast-exiting child ({:?})",
                started.elapsed()
            );
        }
        Ok(())
    }

    #[test]
    fn pre_submission_rpc_cancels_promptly_while_post_submission_ignores_stop() -> Result<()> {
        use std::os::unix::net::UnixStream;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        // Pre-submission frame() blocked on a slow app-server (30s deadline)
        // must wake immediately when stop_flag + stop_pipe signal shutdown.
        let mut peer = echo()?;
        peer.end = Instant::now() + Duration::from_secs(30);
        let flag = Arc::new(AtomicBool::new(false));
        let (rx, tx) = UnixStream::pair()?;
        rx.set_nonblocking(true)?;
        peer.stop_flag = Some(flag.clone());
        peer.stop_pipe = Some(Arc::new(rx));
        let trigger = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            flag.store(true, Ordering::Relaxed);
            drop(tx);
        });
        let started = Instant::now();
        let err = peer.read().unwrap_err();
        trigger.join().unwrap();
        assert_eq!(err.to_string(), "stopping");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "pre-submission Rpc::read hung on stop ({:?})",
            started.elapsed()
        );
        drop(peer);

        // Pre-submission write() blocked on a full nonblocking pipe must also
        // wake immediately on stop instead of waiting for the 30s deadline.
        let mut sleeper = Command::new("/bin/sleep")
            .arg("10")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = sleeper.stdin.take().context("missing stdin")?;
        let output = sleeper.stdout.take().context("missing stdout")?;
        nonblocking(&input)?;
        nonblocking(&output)?;
        let flag = Arc::new(AtomicBool::new(false));
        let (rx, tx) = UnixStream::pair()?;
        rx.set_nonblocking(true)?;
        let mut stuck = Rpc {
            child: sleeper,
            input: Some(input),
            output: BufReader::new(output),
            end: Instant::now() + Duration::from_secs(30),
            left: TOTAL,
            cancel_on_stop: true,
            stop_flag: Some(flag.clone()),
            stop_pipe: Some(Arc::new(rx)),
        };
        let trigger = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            flag.store(true, Ordering::Relaxed);
            drop(tx);
        });
        let payload = json!({"id":1,"pad":"z".repeat(12 * 1024)});
        let started = Instant::now();
        let mut cancelled = false;
        for _ in 0..32 {
            match stuck.write(&payload) {
                Ok(()) => {}
                Err(e) => {
                    assert_eq!(e.to_string(), "stopping");
                    cancelled = true;
                    break;
                }
            }
        }
        trigger.join().unwrap();
        assert!(
            cancelled,
            "pre-submission Rpc::write did not cancel on stop"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "pre-submission Rpc::write hung on stop ({:?})",
            started.elapsed()
        );
        drop(stuck);

        // Once begin_submission() is called, an already-set stop signal must
        // NOT abort the in-flight turn response.
        let mut committed = echo()?;
        let flag = Arc::new(AtomicBool::new(true));
        let (rx, tx) = UnixStream::pair()?;
        rx.set_nonblocking(true)?;
        drop(tx);
        committed.stop_flag = Some(flag);
        committed.stop_pipe = Some(Arc::new(rx));
        committed.begin_submission();
        committed.write(&json!({"id":3,"result":{"ok":true}}))?;
        let reply = committed.response(3)?;
        assert_eq!(reply["result"]["ok"], true);
        Ok(())
    }
}
