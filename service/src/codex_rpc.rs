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
}

impl Rpc {
    pub fn open(home: &Path, cwd: &Path) -> Result<Self> {
        let config = home.join(".codex");
        let mut child = Command::new(dispatch::codex_path(home)?)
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
    pub fn allow_turn(&mut self) {
        self.end = Instant::now() + Duration::from_secs(900);
    }
    pub fn write(&mut self, data: &Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(data)?;
        ensure!(bytes.len() <= 16 * 1024, "oversized request");
        bytes.push(b'\n');
        self.input
            .as_mut()
            .context("closed Codex input")?
            .write_all(&bytes)?;
        Ok(())
    }
    // A partial frame must not disable the deadline. Arm the pipe only when
    // the buffered bytes have been consumed. Never log the JSON stream.
    fn frame(&mut self) -> Result<Value> {
        let mut line = Vec::new();
        loop {
            let time = self
                .end
                .checked_duration_since(Instant::now())
                .context("Codex deadline")?;
            if self.output.buffer().is_empty() {
                let ready = Events::new()?;
                ready.readable(self.output.get_ref())?;
                ensure!(ready.wait(time)?, "Codex deadline");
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
            if v.get("method").is_none() || v.get("id").is_none() {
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
        if self.child.try_wait().is_ok_and(|s| s.is_some()) {
            return;
        }
        if let Ok(e) = Events::new()
            && e.process(self.child.id() as usize).is_ok()
        {
            let _ = e.wait(Duration::from_secs(3));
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
}
