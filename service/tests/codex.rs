//! Optional Codex contract test. Real CLI, isolated home, loopback-only model.
//! Run with: sh packaging/timeout.sh 90 cargo test --release --locked --test codex -- --ignored
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const AW: &str = env!("CARGO_BIN_EXE_agent-wake");
#[cfg(feature = "browser-tests")]
#[path = "support/browser.rs"]
mod browser;
#[cfg(feature = "mail-tests")]
#[path = "support/quiet.rs"]
mod quiet;
#[cfg(any(feature = "browser-tests", feature = "mail-tests"))]
mod support;
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn command(home: &Path, program: &Path) -> Command {
    let mut c = Command::new(program);
    c.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("CODEX_HOME", home.join(".codex"))
        .current_dir(home)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    c
}
fn checked(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd.output()?;
    ensure!(
        out.status.success(),
        "failed command in isolated profile: {cmd:?}"
    );
    Ok(out.stdout)
}
fn request(stream: &TcpStream) -> Result<String> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.take(4 * 1024 * 1024));
    let mut line = String::new();
    reader.read_line(&mut line)?;
    ensure!(
        line.starts_with("POST /v1/responses "),
        "unexpected model endpoint"
    );
    let mut len = None;
    loop {
        line.clear();
        ensure!(reader.read_line(&mut line)? > 0, "incomplete headers");
        if line == "\r\n" {
            break;
        }
        if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            len = Some(size.trim().parse::<usize>()?);
        }
    }
    let size = len.context("missing response request length")?;
    ensure!(size <= 4 * 1024 * 1024, "oversized request");
    let mut payload = vec![0; size];
    reader.read_exact(&mut payload)?;
    Ok(String::from_utf8(payload)?)
}

fn reply(stream: TcpStream) -> Result<()> {
    respond(stream, "ACK")
}
fn respond(mut stream: TcpStream, text: &str) -> Result<()> {
    let s = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_local\"}}\n\n",
        "data: {\"type\":\"response.output_item.done\",\"item\":{\"id\":\"msg_local\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"ACK\"}]}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_local\",\"status\":\"completed\",\"output\":[]}}\n\n"
    );
    let s = s.replace("\"ACK\"", &serde_json::to_string(text)?);
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{s}",
        s.len()
    )?;
    Ok(())
}

fn wait_until(mut ok: impl FnMut() -> bool) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(8);
    while !ok() {
        ensure!(Instant::now() < end, "fixture setup timed out");
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn arm(h: &Path, thread: &str, state: &str) -> Result<(String, Running)> {
    arm_with(h, thread, state, &[])
}

fn arm_with(h: &Path, thread: &str, state: &str, options: &[&str]) -> Result<(String, Running)> {
    let until = (std::time::UNIX_EPOCH.elapsed()?.as_secs() + 65).to_string();
    let child = command(h, Path::new(AW))
        .current_dir(h.join("Documents"))
        .args([
            "watch",
            "--target",
            "codex",
            "--session",
            thread,
            "--until",
            &until,
        ])
        .args(options)
        .args(["signal", state])
        .stdout(Stdio::piped())
        .spawn()?;
    wait_until(|| {
        fs::read_dir(h.join("Library/Application Support/Agent Wake/pending"))
            .is_ok_and(|d| d.count() == 1)
    })?;
    let service = Running(command(h, Path::new(AW)).arg("serve").spawn()?);
    let watch = child.wait_with_output()?;
    ensure!(watch.status.success(), "could not register signal");
    let info: Value = serde_json::from_slice(&watch.stdout)?;
    let id = info["id"].as_str().context("missing watch id")?;
    Ok((id.into(), service))
}
fn trigger(h: &Path, thread: &str, state: &str) -> Result<String> {
    let (id, mut service) = arm(h, thread, state)?;
    let id = id.as_str();
    checked(command(h, Path::new(AW)).args(["emit", id, "--generation", "1"]))?;
    let msg: Value = serde_json::from_slice(&checked(command(h, Path::new(AW)).args([
        "await",
        id,
        "--timeout",
        "15",
    ]))?)?;
    assert_eq!(msg["session"], thread);
    assert_eq!(msg["state"], state);
    ensure!(service.0.wait()?.success(), "listener failed");
    Ok(id.into())
}

fn cli(h: &Path) -> Result<PathBuf> {
    let real = std::env::home_dir().context("home")?;
    for p in [
        PathBuf::from(
            "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
        ),
        PathBuf::from("/Applications/Codex.app/Contents/Resources/codex"),
        real.join(".npm-global/bin/codex"),
        real.join(".local/bin/codex"),
        PathBuf::from("/opt/homebrew/bin/codex"),
        PathBuf::from("/usr/local/bin/codex"),
    ] {
        if p.is_file() {
            fs::create_dir_all(h.join(".local/bin"))?;
            symlink(&p, h.join(".local/bin/codex"))?;
            return Ok(p);
        }
    }
    anyhow::bail!("Codex CLI required")
}

fn fixture() -> Result<(tempfile::TempDir, PathBuf, PathBuf, TcpListener)> {
    // Short, private canonical directory for the local Unix socket.
    let tmp = tempfile::tempdir_in("/tmp")?;
    let h = tmp.path().canonicalize()?;
    let cli = cli(&h)?;
    let cfg = h.join(".codex");
    let skill = h.join(".agents/skills/agent-wake");
    for d in [&cfg, &skill, &h.join("Documents")] {
        fs::create_dir_all(d)?
    }
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: agent-wake\ndescription: Isolated test of typed skill invocation\n---\n<!-- agent-wake:skill-event-v1 -->\nFIXTURE_SKILL_ONLY\n",
    )?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    fs::write(
        cfg.join("config.toml"),
        format!(
            r#"
model="local-probe"
model_provider="fixture"
[analytics]
enabled=false
[model_providers.fixture]
name="isolated"
base_url="http://{}/v1"
wire_api="responses"
requires_openai_auth=false
"#,
            listener.local_addr()?
        ),
    )?;
    Ok((tmp, h, cli, listener))
}

fn seed(h: &Path, cli: &Path) -> Result<String> {
    let out =
        checked(command(h, cli).args(["exec", "--skip-git-repo-check", "--json", "LOCAL_SEED"]))?;
    let first: Value =
        serde_json::from_slice(out.split(|&v| v == b'\n').next().context("missing seed")?)?;
    Ok(first["thread_id"]
        .as_str()
        .context("missing thread")?
        .to_owned())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn codex_tool_event_and_skill_only_queue() -> Result<()> {
    let (_tmp, h, cli, listener) = fixture()?;
    let cfg = h.join(".codex");
    let (progress, events) = mpsc::channel();
    let (resume, gate) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for expected in [
            "LOCAL_SEED",
            "Agent Wake |",
            "LOCAL_OWNER",
            "FIXTURE_SKILL_ONLY",
        ] {
            let (s, _) = listener.accept()?;
            ensure!(request(&s)?.contains(expected), "missing {expected}");
            progress.send(expected)?;
            if expected == "FIXTURE_SKILL_ONLY" {
                gate.recv_timeout(Duration::from_secs(12))?;
            }
            reply(s)?;
        }
        Ok(())
    });
    let event = |key: &str| -> Result<()> {
        assert_eq!(events.recv_timeout(Duration::from_secs(24))?, key);
        Ok(())
    };
    let thread_id = seed(&h, &cli)?;
    event("LOCAL_SEED")?;
    let tid = thread_id.as_str();
    let id = trigger(&h, tid, "resumed")?;
    event("Agent Wake |")?;
    checked(command(&h, Path::new(AW)).args(["finish", &id, "--generation", "1"]))?;

    let socket = cfg.join("probe.sock");
    let url = format!("unix://{}", socket.display());
    let _owner = Running(
        command(&h, &cli)
            .args(["app-server", "--listen", &url])
            .stdout(Stdio::null())
            .spawn()?,
    );
    wait_until(|| socket.exists())?;
    checked(command(&h, &cli).args([
        "queue",
        "--remote",
        &url,
        "--thread",
        tid,
        "--message",
        "LOCAL_OWNER",
        "--resume",
    ]))?;
    event("LOCAL_OWNER")?;
    let queued = trigger(&h, tid, "queued")?;
    event("FIXTURE_SKILL_ONLY")?;
    let mut current = command(&h, Path::new(AW));
    current.env("CODEX_THREAD_ID", tid).arg("current");
    let verified: Value = serde_json::from_slice(&checked(&mut current)?)?;
    assert_eq!(verified["id"], queued);
    assert_eq!(verified["generation"], 1);
    checked(command(&h, Path::new(AW)).args(["finish", &queued, "--generation", "1"]))?;
    assert!(!current.output()?.status.success());
    resume.send(())?;
    model.join().expect("local model thread panicked")?;

    let db = rusqlite::Connection::open_with_flags(
        cfg.join("state_5.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let rollout: String = db.query_row(
        "SELECT rollout_path FROM threads WHERE id=?1",
        [tid],
        |row| row.get(0),
    )?;
    let records = || -> Result<Vec<Value>> {
        let lines = fs::read_to_string(&rollout)?;
        Ok(lines
            .lines()
            .map(serde_json::from_str)
            .collect::<serde_json::Result<_>>()?)
    };
    wait_until(|| {
        records().is_ok_and(|events| {
            events
                .iter()
                .filter(|v| v["payload"]["type"] == "task_complete")
                .count()
                == 4
        })
    })?;
    let mut seen = Vec::new();
    for row in records()? {
        if row["type"] != "event_msg" || row["payload"]["type"] != "item_completed" {
            continue;
        }
        let item = &row["payload"]["item"];
        match item["type"].as_str() {
            Some("UserMessage") => {
                let [only] = item["content"].as_array().unwrap().as_slice() else {
                    anyhow::bail!("unexpected user content")
                };
                if only["type"] == "skill" {
                    assert_eq!(only["name"], "agent-wake");
                    assert!(only.get("text").is_none());
                    seen.push("skill".to_string());
                } else {
                    seen.push(only["text"].as_str().unwrap().to_owned());
                }
            }
            Some("FunctionCallOutput") => {
                assert_eq!(item["name"], "agent_wake");
                assert!(item["output"].as_str().unwrap().contains(&id));
                seen.push("tool".to_string());
            }
            _ => (),
        }
    }
    assert_eq!(seen, ["LOCAL_SEED", "tool", "LOCAL_OWNER", "skill"]);
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn codex_same_session_rearm_during_cold_turn() -> Result<()> {
    rearm_during_handler("direct")?;
    rearm_during_handler("background")
}

fn rearm_during_handler(mode: &str) -> Result<()> {
    let (_tmp, h, cli, listener) = fixture()?;
    let (requests, model) = mpsc::channel();
    let worker = thread::spawn(move || -> Result<()> {
        for _ in 0..3 {
            let (s, _) = listener.accept()?;
            let payload = request(&s)?;
            requests.send((s, payload))?;
        }
        Ok(())
    });
    let recv = |expected: &str| -> Result<TcpStream> {
        let (s, body) = model.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "wrong generation or input type");
        Ok(s)
    };
    let child = thread::spawn({
        let (h, cli) = (h.clone(), cli.clone());
        move || seed(&h, &cli)
    });
    reply(recv("LOCAL_SEED")?)?;
    let tid = child.join().expect("seed thread panicked")?;
    checked(command(&h, Path::new(AW)).args(["codex-delivery", mode]))?;
    let (id, mut service) = arm(&h, &tid, "burst")?;
    let op = |name: &str, n: &str| {
        checked(command(&h, Path::new(AW)).args([name, &id, "--generation", n]))
    };
    op("emit", "1")?;
    let first = recv(&format!("Agent Wake | {id} | 1."))?;
    // The handler rearms before the model returns. A separate observer
    // receives the next event while the first app server still owns the
    // thread. It must not enqueue into that server immediately before EOF.
    op("rearm", "1")?;
    op("emit", "2")?;
    let pending = command(&h, Path::new(AW))
        .args(["await", &id, "--generation", "2", "--timeout", "1"])
        .output()?;
    let job: Value =
        serde_json::from_slice(&checked(command(&h, Path::new(AW)).args(["show", &id]))?)?;
    respond(first, "AGENT_WAKE_SILENT")?;
    ensure!(
        !pending.status.success() && job["phase"] == "dispatching",
        "second event handed to temporary writer: {}",
        job["phase"]
    );
    respond(
        recv(&format!("Agent Wake | {id} | 2."))?,
        "AGENT_WAKE_SILENT",
    )?;
    let end: Value = serde_json::from_slice(&checked(command(&h, Path::new(AW)).args([
        "await",
        &id,
        "--generation",
        "2",
        "--timeout",
        "15",
    ]))?)?;
    assert_eq!(end["state"], "resumed");
    assert_eq!(end["session"], tid);
    op("finish", "2")?;
    ensure!(service.0.wait()?.success());
    worker.join().expect("model thread panicked")?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn persistent_turn_waits_and_late_acknowledgement() -> Result<()> {
    let (_tmp, h, cli, listener) = fixture()?;
    let (requests, model) = mpsc::channel();
    let worker = thread::spawn(move || -> Result<()> {
        for _ in 0..3 {
            let (s, _) = listener.accept()?;
            let payload = request(&s)?;
            requests.send((s, payload))?;
        }
        Ok(())
    });
    let recv = |expected: &str| -> Result<TcpStream> {
        let (s, body) = model.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "unexpected queued input");
        Ok(s)
    };
    let child = thread::spawn({
        let (h, cli) = (h.clone(), cli.clone());
        move || seed(&h, &cli)
    });
    reply(recv("LOCAL_SEED")?)?;
    let tid = child.join().expect("seed thread panicked")?;
    let socket = h.join(".codex/probe.sock");
    let url = format!("unix://{}", socket.display());
    let _owner = Running(
        command(&h, &cli)
            .args(["app-server", "--listen", &url])
            .stdout(Stdio::null())
            .spawn()?,
    );
    wait_until(|| socket.exists())?;
    let queue = |text: &str| {
        checked(command(&h, &cli).args([
            "queue",
            "--remote",
            &url,
            "--thread",
            &tid,
            "--message",
            text,
            "--resume",
        ]))
    };
    queue("LOCAL_OWNER")?;
    let active = recv("LOCAL_OWNER")?;
    let root = h.join("Library/Application Support/Agent Wake");
    let (id, mut service) = arm(&h, &tid, "persistent")?;
    let op = |name: &str, n: u32| {
        let mut cmd = command(&h, Path::new(AW));
        cmd.env("CODEX_THREAD_ID", &tid)
            .args([name, &id, "--generation", &n.to_string()]);
        cmd
    };
    let rearm = |n| -> Result<Running> {
        let cmd = op("rearm", n).stdout(Stdio::piped()).spawn()?;
        wait_until(|| root.join("pending").join(&id).exists())?;
        let next = Running(command(&h, Path::new(AW)).arg("serve").spawn()?);
        let out = cmd.wait_with_output()?;
        ensure!(out.status.success(), "rearm failed");
        let state: Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(state["state"], "armed");
        assert_eq!(state["generation"], n + 1);
        Ok(next)
    };
    // Keep the same desktop writer busy across a burst of deliveries.
    for n in 1..=40 {
        let wait = op("await", n)
            .args(["--timeout", "8"])
            .stdout(Stdio::piped())
            .spawn()?;
        wait_until(|| {
            fs::read_dir(&root).is_ok_and(|mut files| {
                files.any(|entry| {
                    entry.is_ok_and(|f| f.file_name().to_string_lossy().starts_with("await-"))
                })
            })
        })?;
        checked(&mut op("emit", n))?;
        let out = wait.wait_with_output()?;
        ensure!(out.status.success(), "active turn missed signal");
        let state: Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(state["state"], "matched");
        assert_eq!(state["generation"], n);
        ensure!(service.0.wait()?.success());
        service = rearm(n)?;
    }
    // Timeouts withdraw the claim. Both a late rearm and a late finish
    // remove only their pending submission, leaving a real message intact.
    assert!(
        !op("await", 41)
            .args(["--timeout", "1"])
            .output()?
            .status
            .success()
    );
    for n in [41, 42] {
        checked(&mut op("emit", n))?;
        // Observe from outside the target session so this assertion does
        // not itself take ownership while the adapter is starting.
        let out = checked(
            op("await", n)
                .env_remove("CODEX_THREAD_ID")
                .args(["--timeout", "10"]),
        )?;
        let state: Value = serde_json::from_slice(&out)?;
        assert_eq!(state["state"], "queued");
        ensure!(service.0.wait()?.success());
        if n == 41 {
            service = rearm(n)?;
        } else {
            queue("KEEP_USER_INPUT")?;
            checked(&mut op("finish", n))?;
        }
    }
    reply(active)?;
    let (s, body) = model.recv_timeout(Duration::from_secs(12))?;
    ensure!(
        body.contains("KEEP_USER_INPUT") && !body.contains("FIXTURE_SKILL_ONLY"),
        "stale skill or missing user message"
    );
    reply(s)?;
    worker.join().expect("model thread panicked")?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn idle_delivery_does_not_enqueue_after_the_waiter_times_out() -> Result<()> {
    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..3 {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(24))?;
        ensure!(
            body.contains(expected) && !body.contains("FIXTURE_SKILL_ONLY"),
            "expected a tool event, never a queued skill"
        );
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let thread_id = seed_thread.join().expect("seed thread panicked")?;
    let socket = home.join(".codex/probe.sock");
    let url = format!("unix://{}", socket.display());
    let owner = Running(
        command(&home, &cli)
            .args(["app-server", "--listen", &url])
            .stdout(Stdio::null())
            .spawn()?,
    );
    wait_until(|| socket.exists())?;
    checked(command(&home, &cli).args([
        "queue",
        "--remote",
        &url,
        "--thread",
        &thread_id,
        "--message",
        "LOCAL_OWNER",
        "--resume",
    ]))?;
    let busy = next("LOCAL_OWNER")?;
    let (id, mut service) = arm_with(&home, &thread_id, "idle-only", &["--codex-idle-only"])?;
    let wait = || {
        let mut command = command(&home, Path::new(AW));
        command.args(["await", &id, "--generation", "1"]);
        command
    };
    let expired = wait()
        .env("CODEX_THREAD_ID", &thread_id)
        .args(["--timeout", "1"])
        .output()?;
    ensure!(!expired.status.success(), "foreground wait should expire");
    checked(command(&home, Path::new(AW)).args(["emit", &id, "--generation", "1"]))?;
    let still_pending = wait().args(["--timeout", "3"]).output()?;
    ensure!(
        !still_pending.status.success(),
        "occupied thread received a queue entry"
    );
    let stored: Value =
        serde_json::from_slice(&checked(command(&home, Path::new(AW)).args(["show", &id]))?)?;
    ensure!(
        stored["phase"] == "dispatching" && stored["runtime"].get("codex_submission").is_none(),
        "event must stay in Agent Wake"
    );
    reply(busy)?;
    // The fixture owns this app-server. An unrelated Codex server must never be closed.
    drop(owner);
    reply(next(&format!("Agent Wake | {id} | 1."))?)?;
    let result: Value = serde_json::from_slice(&checked(wait().args(["--timeout", "18"]))?)?;
    assert_eq!(result["state"], "resumed");
    assert_eq!(result["codex_idle_only"], true);
    checked(command(&home, Path::new(AW)).args(["finish", &id, "--generation", "1"]))?;
    ensure!(service.0.wait()?.success());
    model.join().expect("local model thread panicked")?;
    Ok(())
}

// A separate, ordinary client holds exactly the same writer as the desktop.
// These tests use only the temporary profile and the loopback model above.
struct Desktop {
    child: Running,
    stream: BufReader<std::process::ChildStdout>,
    seq: u32,
}

impl Desktop {
    fn open(home: &Path, cli: &Path) -> Result<Self> {
        let mut child = Running(
            command(home, cli)
                .args(["app-server", "--stdio"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?,
        );
        let stream = BufReader::new(child.0.stdout.take().unwrap());
        let mut client = Self {
            child,
            stream,
            seq: 0,
        };
        let init = client.call(
            "initialize",
            serde_json::json!({
                "clientInfo":{"name":"foreground_test","version":"1"},
                "capabilities":{"experimentalApi":true}
            }),
        )?;
        assert_eq!(init["codexHome"], home.join(".codex").to_str().unwrap());
        client.write(serde_json::json!({"method":"initialized"}))?;
        Ok(client)
    }

    fn write(&mut self, request: Value) -> Result<()> {
        writeln!(self.child.0.stdin.as_mut().unwrap(), "{request}")?;
        Ok(())
    }

    fn read(&mut self) -> Result<Value> {
        let mut line = String::new();
        ensure!(
            self.stream.read_line(&mut line)? > 0,
            "desktop disconnected"
        );
        Ok(serde_json::from_str(&line)?)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        self.write(serde_json::json!({"id":self.seq,"method":method,"params":params}))?;
        loop {
            let msg = self.read()?;
            if msg["id"] == self.seq && msg.get("method").is_none() {
                ensure!(
                    msg["error"].is_null(),
                    "{method} rejected: {}",
                    msg["error"]
                );
                return Ok(msg["result"].clone());
            }
        }
    }

    fn start(&mut self, session: &str) -> Result<Value> {
        self.call(
            "thread/resume",
            serde_json::json!({"threadId":session,"excludeTurns":true}),
        )?;
        let response = self.call("turn/start", serde_json::json!({
            "threadId":session, "input":[{"type":"text","text":"HUMAN_INPUT","text_elements":[]}]
        }))?;
        ensure!(response["turn"]["id"].is_string());
        Ok(response["turn"]["id"].clone())
    }

    fn empty(&mut self, session: &str) -> Result<()> {
        let queue = self.call("thread/queue/list", serde_json::json!({"threadId":session}))?;
        assert_eq!(queue["data"], serde_json::json!([]));
        Ok(())
    }

    fn completed(&mut self, turn: &Value) -> Result<()> {
        loop {
            let msg = self.read()?;
            if msg["method"] == "turn/completed" && msg["params"]["turn"]["id"] == *turn {
                assert_eq!(msg["params"]["turn"]["status"], "completed");
                return Ok(());
            }
        }
    }
}

fn concurrent_input(user_first: bool, foreground_wait: bool, mode: &str) -> Result<()> {
    use serde_json::json;
    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..if foreground_wait { 3 } else { 4 } {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "missing {expected}");
        ensure!(
            !body.contains("FIXTURE_SKILL_ONLY"),
            "queued an empty skill"
        );
        if expected.starts_with("Agent Wake |") {
            assert!(body.contains("LOCAL_SEED"), "lost the original context");
        }
        if expected == "HUMAN_FOLLOWUP" {
            assert_eq!(body.matches(expected).count(), 1);
            assert!(!body.contains("Agent Wake |"));
        }
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let tid = seed_thread.join().unwrap()?;
    let aw = || command(&home, Path::new(AW));
    checked(aw().args(["codex-delivery", mode]))?;
    let mut desktop = Desktop::open(&home, &cli)?;
    let (id, mut service) = arm_with(
        &home,
        &tid,
        "interactive",
        if user_first {
            &[]
        } else {
            &["--codex-idle-only"]
        },
    )?;
    let pending = if user_first {
        Some((desktop.start(&tid)?, next("HUMAN_INPUT")?))
    } else {
        None
    };
    let root = home.join("Library/Application Support/Agent Wake");
    let waiter = if foreground_wait {
        let child = aw()
            .env("CODEX_THREAD_ID", &tid)
            .args(["await", &id, "--generation", "1", "--timeout", "10"])
            .stdout(Stdio::piped())
            .spawn()?;
        wait_until(|| {
            fs::read_dir(&root).is_ok_and(|mut list| {
                list.any(|e| e.is_ok_and(|f| f.file_name().to_string_lossy().starts_with("await-")))
            })
        })?;
        Some(child)
    } else {
        None
    };
    checked(aw().args(["emit", &id, "--generation", "1"]))?;
    let handler = if foreground_wait {
        None
    } else {
        Some(next(&format!("Agent Wake | {id} | 1."))?)
    };
    let (turn, request) = match pending {
        Some(active) => active,
        None => (desktop.start(&tid)?, next("HUMAN_INPUT")?),
    };
    desktop.empty(&tid)?;
    let steer = desktop.call(
        "turn/steer",
        json!({
            "threadId":tid,"expectedTurnId":turn,
            "input":[{"type":"text","text":"HUMAN_FOLLOWUP","text_elements":[]}]
        }),
    )?;
    assert_eq!(steer["turnId"], turn);
    if let Some(in_flight) = handler {
        let name = fs::read_dir(&root)?
            .filter_map(Result::ok)
            .find_map(|file| {
                file.file_name()
                    .to_str()?
                    .strip_prefix("codex-run-")
                    .map(str::to_string)
            })
            .context("missing temporary worker")?;
        assert_ne!(name, tid);
        let check: Value =
            serde_json::from_slice(&checked(aw().env("CODEX_THREAD_ID", name).arg("current"))?)?;
        assert_eq!(check["id"], id);
        assert_eq!(check["session"], tid);
        if mode == "local" {
            respond(in_flight, "LOCAL_ONLY")?;
            // Keep the human turn open until after the result is readable.
            wait_until(|| service.0.try_wait().is_ok_and(|e| e.is_some()))?;
            let read = || checked(aw().env("CODEX_THREAD_ID", &tid).arg("codex-results"));
            let data: Value = serde_json::from_slice(&read()?)?;
            assert_eq!(data["report"]["answer"], "LOCAL_ONLY");
            assert_eq!(data["report"]["id"], id);
            assert_eq!(data["report"]["generation"], 1);
            checked(aw().args([
                "codex-results",
                "--session",
                &tid,
                "--acknowledge",
                data["ticket"].as_str().context("missing result ticket")?,
            ]))?;
            assert!(read()?.is_empty());
        } else {
            respond(in_flight, "AGENT_WAKE_SILENT")?;
        }
    }
    if let Some(child) = waiter {
        let out = child.wait_with_output()?;
        ensure!(out.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout)?["state"],
            "matched"
        );
    }
    reply(request)?;
    reply(next("HUMAN_FOLLOWUP")?)?;
    desktop.completed(&turn)?;
    ensure!(service.0.wait()?.success());
    desktop.empty(&tid)?;
    let status: Value = serde_json::from_slice(&checked(aw().args(["show", &id]))?)?;
    assert_eq!(
        status["phase"],
        if foreground_wait {
            "matched"
        } else {
            "resumed"
        }
    );
    let turns = desktop.call(
        "thread/turns/list",
        json!({"threadId":tid,"limit":10,"itemsView":"summary"}),
    )?;
    let turns = turns["data"].as_array().unwrap();
    assert_eq!(turns.len(), 2);
    let rows: Vec<_> = turns
        .iter()
        .flat_map(|t| t["items"].as_array().unwrap())
        .filter(|item| item["type"] == "userMessage")
        .map(|item| item["content"][0]["text"].as_str())
        .collect();
    assert_eq!(rows, [Some("HUMAN_INPUT"), Some("LOCAL_SEED")]);
    let steers: Vec<_> = turns[0]["metadata"]["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["record"]["type"] == "steer")
        .map(|r| r["record"]["input"]["text"].as_str())
        .collect();
    assert_eq!(steers, [Some("HUMAN_FOLLOWUP")]);
    checked(aw().args(["finish", &id, "--generation", "1"]))?;
    model.join().unwrap()?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn automatic_wake_keeps_the_original_writable() -> Result<()> {
    concurrent_input(false, false, "background")?;
    concurrent_input(true, false, "background")?;
    concurrent_input(true, true, "background")
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn local_result_never_takes_the_original_writer() -> Result<()> {
    concurrent_input(false, false, "local")?;
    concurrent_input(true, false, "local")?;
    concurrent_input(true, true, "local")
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn background_result_follows_human_input_once() -> Result<()> {
    final_result(false)?;
    final_result(true)
}

fn final_result(queued: bool) -> Result<()> {
    use serde_json::json;
    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..4 {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "missing {expected}");
        ensure!(!body.contains("FIXTURE_SKILL_ONLY"));
        if expected == "VERIFIED_RESULT" {
            ensure!(body.contains("HUMAN_INPUT") && !body.contains("Agent Wake |"));
        }
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let tid = seed_thread.join().unwrap()?;
    let aw = || command(&home, Path::new(AW));
    checked(aw().args(["codex-delivery", "background"]))?;
    let (id, mut service) = arm_with(&home, &tid, "summary", &["--codex-idle-only"])?;
    checked(aw().args(["emit", &id, "--generation", "1"]))?;
    let handler = next(&format!("Agent Wake | {id} | 1."))?;
    let mut desktop = Desktop::open(&home, &cli)?;
    let turn = desktop.start(&tid)?;
    let human = next("HUMAN_INPUT")?;
    let mut handler = Some(handler);
    if !queued {
        respond(handler.take().unwrap(), "VERIFIED_RESULT")?;
        wait_until(|| {
            checked(aw().args(["show", &id]))
                .ok()
                .and_then(|body| serde_json::from_slice::<Value>(&body).ok())
                .is_some_and(|watch| watch["phase"] == "resumed")
        })?;
        let outbox = home.join("Library/Application Support/Agent Wake/codex-outbox");
        assert_eq!(fs::read_dir(&outbox)?.count(), 1);
        assert!(receive.recv_timeout(Duration::from_secs(1)).is_err());
        // Simulate a listener crash after the worker exits, while the
        // desktop still holds the original conversation open.
        service.0.kill()?;
        assert!(!service.0.wait()?.success());
        service = Running(aw().arg("serve").spawn()?);
        assert_eq!(fs::read_dir(&outbox)?.count(), 1);
        assert!(receive.recv_timeout(Duration::from_secs(1)).is_err());
    }
    desktop.empty(&tid)?;
    reply(human)?;
    desktop.completed(&turn)?;
    drop(desktop);
    if let Some(handler) = handler {
        let mut writer = Desktop::open(&home, &cli)?;
        let input = json!([{"type":"text","text":"USER_DRAFT","text_elements":[]}]);
        let added = writer.call(
            "thread/queue/add",
            json!({
                "threadId":tid,"clientUserMessageId":"user-draft","input":input
            }),
        )?;
        let row = &added["queuedSubmission"];
        assert_eq!(row["input"], input);
        respond(handler, "VERIFIED_RESULT")?;
        assert!(receive.recv_timeout(Duration::from_secs(1)).is_err());
        let pending = writer.call("thread/queue/list", json!({"threadId":tid}))?;
        assert_eq!(pending["data"], json!([row]));
        // The test user chooses to discard the draft.
        writer.call(
            "thread/queue/delete",
            json!({"threadId":tid,"queuedSubmissionId":row["id"]}),
        )?;
    }
    respond(next("VERIFIED_RESULT")?, "VERIFIED_RESULT")?;
    ensure!(service.0.wait()?.success());
    model.join().unwrap()?;
    let status: Value = serde_json::from_slice(&checked(aw().args(["show", &id]))?)?;
    assert_eq!(status["phase"], "resumed");
    let mut desktop = Desktop::open(&home, &cli)?;
    desktop.empty(&tid)?;
    let turns = desktop.call(
        "thread/turns/list",
        json!({"threadId":tid,"limit":10,"itemsView":"summary"}),
    )?;
    let turns = turns["data"].as_array().unwrap();
    assert_eq!(turns.len(), 3);
    let replies = turns[0]["items"].as_array().unwrap();
    assert!(replies.iter().all(|i| i["type"] != "userMessage"));
    assert_eq!(
        replies
            .iter()
            .filter(|i| i["type"] == "agentMessage" && i["text"] == "VERIFIED_RESULT")
            .count(),
        1
    );
    assert!(
        !fs::read_dir(home.join("Library/Application Support/Agent Wake"))?
            .any(|r| r.is_ok_and(|e| e.file_name().to_string_lossy().starts_with("codex-result-")))
    );
    assert_eq!(
        fs::read_dir(home.join("Library/Application Support/Agent Wake/codex-outbox"))?.count(),
        0
    );
    checked(aw().args(["finish", &id, "--generation", "1"]))?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn background_publication_wakes_promptly_after_long_busy_turn() -> Result<()> {
    delayed_publication(false)
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn background_publication_wakes_when_desktop_releases_after_turn() -> Result<()> {
    delayed_publication(true)
}

fn delayed_publication(retain_writer: bool) -> Result<()> {
    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..4 {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "missing {expected}");
        ensure!(!body.contains("FIXTURE_SKILL_ONLY"));
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let tid = seed_thread.join().unwrap()?;
    let aw = || command(&home, Path::new(AW));
    checked(aw().args(["codex-delivery", "background"]))?;
    let (id, mut service) = arm_with(&home, &tid, "prompt-wake", &["--codex-idle-only"])?;
    checked(aw().args(["emit", &id, "--generation", "1"]))?;
    let handler = next(&format!("Agent Wake | {id} | 1."))?;
    let mut desktop = Desktop::open(&home, &cli)?;
    let turn = desktop.start(&tid)?;
    let human = next("HUMAN_INPUT")?;
    respond(handler, "PROMPT_WAKE_RESULT")?;
    let outbox = home.join("Library/Application Support/Agent Wake/codex-outbox");
    wait_until(|| fs::read_dir(&outbox).is_ok_and(|d| d.count() == 1))?;
    // Hold the chat busy past the 1s + 2s + 4s backoff steps so the fallback
    // timer has escalated to >= 8s before the human turn completes.
    thread::sleep(Duration::from_secs(5));
    assert_eq!(fs::read_dir(&outbox)?.count(), 1);
    assert!(receive.try_recv().is_err());

    // Holding an exclusive lock on the outbox report blocks prepare-upgrade.
    let ticket_path = fs::read_dir(&outbox)?.next().unwrap()?.path();
    let held = fs::File::open(&ticket_path)?;
    held.try_lock()?;
    assert!(!aw().arg("prepare-upgrade").output()?.status.success());
    held.unlock()?;
    drop(held);

    reply(human)?;
    desktop.completed(&turn)?;
    if retain_writer {
        // The real desktop retains the lock after recording task_complete.
        // Allow the post-completion retry to back off with no more turn events.
        thread::sleep(Duration::from_secs(10));
        desktop.empty(&tid)?;
        assert_eq!(fs::read_dir(&outbox)?.count(), 1);
        assert!(receive.try_recv().is_err());
    }
    let freed = Instant::now();
    drop(desktop);
    let publish_stream = next("PROMPT_WAKE_RESULT")?;
    assert!(
        freed.elapsed() < Duration::from_secs(5),
        "publication waited on fallback backoff instead of waking on turn completion ({:?})",
        freed.elapsed()
    );
    respond(publish_stream, "PROMPT_WAKE_RESULT")?;
    ensure!(service.0.wait()?.success());
    model.join().unwrap()?;
    assert_eq!(fs::read_dir(&outbox)?.count(), 0);
    checked(aw().args(["finish", &id, "--generation", "1"]))?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn sigterm_during_idle_only_wait_defers_cleanly_without_uncertain() -> Result<()> {
    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..3 {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "missing {expected}");
        ensure!(!body.contains("FIXTURE_SKILL_ONLY"));
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let tid = seed_thread.join().unwrap()?;
    let aw = || command(&home, Path::new(AW));
    // Register in non-protected home so the watch runs in a listener worker
    // thread (reader == null) rather than a detached host-events process.
    let until = (std::time::UNIX_EPOCH.elapsed()?.as_secs() + 65).to_string();
    let watch_child = aw()
        .current_dir(&home)
        .args([
            "watch",
            "--target",
            "codex",
            "--session",
            &tid,
            "--until",
            &until,
            "--codex-idle-only",
            "signal",
            "sigterm-defer",
        ])
        .stdout(Stdio::piped())
        .spawn()?;
    wait_until(|| {
        fs::read_dir(home.join("Library/Application Support/Agent Wake/pending"))
            .is_ok_and(|d| d.count() == 1)
    })?;
    let mut service = Running(aw().arg("serve").spawn()?);
    let watch_out = watch_child.wait_with_output()?;
    ensure!(watch_out.status.success(), "could not register signal");
    let info: Value = serde_json::from_slice(&watch_out.stdout)?;
    assert!(info["reader"].is_null());
    let id = info["id"].as_str().context("missing watch id")?.to_owned();

    // Hold the thread busy so the worker parks in codex::send's retry loop.
    let mut desktop = Desktop::open(&home, &cli)?;
    let turn = desktop.start(&tid)?;
    let human = next("HUMAN_INPUT")?;
    checked(aw().args(["emit", &id, "--generation", "1"]))?;
    wait_until(|| {
        checked(aw().args(["show", &id]))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|w| w["phase"] == "dispatching")
    })?;
    thread::sleep(Duration::from_millis(600));

    // Graceful SIGTERM must wake the parked worker immediately, defer the
    // unsent watch back to armed (not uncertain), and exit well under 10s.
    let stopped = Instant::now();
    // SAFETY: positive PID of our own unreaped child.
    assert_eq!(
        unsafe { libc::kill(service.0.id() as i32, libc::SIGTERM) },
        0
    );
    ensure!(service.0.wait()?.success());
    assert!(
        stopped.elapsed() < Duration::from_secs(4),
        "SIGTERM hung waiting on parked idle-only worker ({:?})",
        stopped.elapsed()
    );
    let deferred: Value = serde_json::from_slice(&checked(aw().args(["show", &id]))?)?;
    assert_eq!(deferred["phase"], "armed");
    assert_eq!(deferred["emitted"], true);

    // Restarting the listener resumes waiting and delivers once the thread frees.
    let mut restarted = Running(aw().arg("serve").spawn()?);
    reply(human)?;
    desktop.completed(&turn)?;
    drop(desktop);
    reply(next(&format!("Agent Wake | {id} | 1."))?)?;
    let done: Value =
        serde_json::from_slice(&checked(aw().args(["await", &id, "--timeout", "15"]))?)?;
    assert_eq!(done["state"], "resumed");
    ensure!(restarted.0.wait()?.success());
    model.join().unwrap()?;
    checked(aw().args(["finish", &id, "--generation", "1"]))?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn idle_only_direct_delivery_respects_user_draft_and_wakes_promptly() -> Result<()> {
    use serde_json::json;
    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..4 {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "missing {expected}");
        ensure!(!body.contains("FIXTURE_SKILL_ONLY"));
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let tid = seed_thread.join().unwrap()?;
    let aw = || command(&home, Path::new(AW));
    let (id, mut service) = arm_with(&home, &tid, "draft-and-wake", &["--codex-idle-only"])?;

    // Phase 1: Queue a user draft while the thread is idle. Idle-only direct
    // delivery must check the queue BEFORE calling thread/resume so it neither
    // steals the writer nor triggers Codex to drain the user's draft.
    let mut writer = Desktop::open(&home, &cli)?;
    let input = json!([{"type":"text","text":"USER_DRAFT","text_elements":[]}]);
    let added = writer.call(
        "thread/queue/add",
        json!({"threadId": tid, "clientUserMessageId": "idle-draft", "input": input}),
    )?;
    let draft_id = added["queuedSubmission"]["id"]
        .as_str()
        .context("missing draft id")?
        .to_owned();
    checked(aw().args(["emit", &id, "--generation", "1"]))?;
    thread::sleep(Duration::from_secs(3));
    assert!(
        receive.try_recv().is_err(),
        "idle-only delivery triggered the model while a user draft was queued"
    );
    let pending = writer.call("thread/queue/list", json!({"threadId": tid}))?;
    assert_eq!(pending["data"].as_array().unwrap().len(), 1);
    let stored: Value = serde_json::from_slice(&checked(aw().args(["show", &id]))?)?;
    assert_eq!(stored["phase"], "dispatching");

    // Discard the draft: generation 1 now delivers cleanly.
    writer.call(
        "thread/queue/delete",
        json!({"threadId": tid, "queuedSubmissionId": draft_id}),
    )?;
    reply(next(&format!("Agent Wake | {id} | 1."))?)?;
    let gen1: Value =
        serde_json::from_slice(&checked(aw().args(["await", &id, "--timeout", "15"]))?)?;
    assert_eq!(gen1["state"], "resumed");
    ensure!(service.0.wait()?.success());

    // Phase 2: Rearm generation 2, hold a busy turn past initial backoff
    // (2s + 4s = 6s -> next timer >= 8s), then complete the turn and confirm
    // direct idle-only delivery wakes promptly via rollout turn observation.
    let rearm = aw()
        .args(["rearm", &id, "--generation", "1"])
        .stdout(Stdio::piped())
        .spawn()?;
    wait_until(|| {
        home.join("Library/Application Support/Agent Wake/pending")
            .join(&id)
            .exists()
    })?;
    let mut service = Running(aw().arg("serve").spawn()?);
    ensure!(rearm.wait_with_output()?.status.success());

    let turn = writer.start(&tid)?;
    let human = next("HUMAN_INPUT")?;
    checked(aw().args(["emit", &id, "--generation", "2"]))?;
    thread::sleep(Duration::from_secs(7));
    assert!(receive.try_recv().is_err());

    let freed = Instant::now();
    reply(human)?;
    writer.completed(&turn)?;
    drop(writer);
    reply(next(&format!("Agent Wake | {id} | 2."))?)?;
    assert!(
        freed.elapsed() < Duration::from_secs(5),
        "idle-only direct wake did not wake promptly on turn completion ({:?})",
        freed.elapsed()
    );
    let gen2: Value =
        serde_json::from_slice(&checked(aw().args(["await", &id, "--timeout", "15"]))?)?;
    assert_eq!(gen2["state"], "resumed");
    ensure!(service.0.wait()?.success());
    model.join().unwrap()?;
    checked(aw().args(["finish", &id, "--generation", "2"]))?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn background_publication_delivers_multiple_queued_reports_in_order() -> Result<()> {
    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..6 {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "missing {expected}");
        ensure!(!body.contains("FIXTURE_SKILL_ONLY"));
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let tid = seed_thread.join().unwrap()?;
    let aw = || command(&home, Path::new(AW));
    checked(aw().args(["codex-delivery", "background"]))?;
    let (id1, mut service) = arm_with(&home, &tid, "multi-one", &["--codex-idle-only"])?;
    let until = (std::time::UNIX_EPOCH.elapsed()?.as_secs() + 65).to_string();
    let w2: Value =
        serde_json::from_slice(&checked(aw().current_dir(home.join("Documents")).args([
            "watch",
            "--target",
            "codex",
            "--session",
            &tid,
            "--until",
            &until,
            "--codex-idle-only",
            "signal",
            "multi-two",
        ]))?)?;
    let id2 = w2["id"].as_str().context("missing watch 2")?.to_owned();

    let mut desktop = Desktop::open(&home, &cli)?;
    let turn = desktop.start(&tid)?;
    let human = next("HUMAN_INPUT")?;

    checked(aw().args(["emit", &id1, "--generation", "1"]))?;
    respond(next(&format!("Agent Wake | {id1} | 1."))?, "FIRST_REPORT")?;
    let outbox = home.join("Library/Application Support/Agent Wake/codex-outbox");
    wait_until(|| fs::read_dir(&outbox).is_ok_and(|d| d.count() == 1))?;

    checked(aw().args(["emit", &id2, "--generation", "1"]))?;
    respond(next(&format!("Agent Wake | {id2} | 1."))?, "SECOND_REPORT")?;
    wait_until(|| fs::read_dir(&outbox).is_ok_and(|d| d.count() == 2))?;

    reply(human)?;
    desktop.completed(&turn)?;
    drop(desktop);
    respond(next("FIRST_REPORT")?, "FIRST_REPORT")?;
    respond(next("SECOND_REPORT")?, "SECOND_REPORT")?;
    ensure!(service.0.wait()?.success());
    model.join().unwrap()?;
    assert_eq!(fs::read_dir(&outbox)?.count(), 0);
    assert!(
        !fs::read_dir(home.join("Library/Application Support/Agent Wake"))?
            .any(|r| r.is_ok_and(|e| e.file_name().to_string_lossy().starts_with("codex-result-")))
    );
    checked(aw().args(["finish", &id1, "--generation", "1"]))?;
    checked(aw().args(["finish", &id2, "--generation", "1"]))?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn sigterm_during_contended_non_idle_only_lock_defers_cleanly() -> Result<()> {
    use sha2::{Digest, Sha256};

    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..2 {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "missing {expected}");
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let tid = seed_thread.join().unwrap()?;
    let aw = || command(&home, Path::new(AW));
    let until = (std::time::UNIX_EPOCH.elapsed()?.as_secs() + 65).to_string();
    // Register a non-idle-only Codex watch in non-protected home so delivery
    // runs in an in-process listener worker thread.
    let watch_child = aw()
        .current_dir(&home)
        .args([
            "watch",
            "--target",
            "codex",
            "--session",
            &tid,
            "--until",
            &until,
            "signal",
            "contended-non-idle",
        ])
        .stdout(Stdio::piped())
        .spawn()?;
    wait_until(|| {
        fs::read_dir(home.join("Library/Application Support/Agent Wake/pending"))
            .is_ok_and(|d| d.count() == 1)
    })?;
    let mut service = Running(aw().arg("serve").spawn()?);
    let watch_out = watch_child.wait_with_output()?;
    ensure!(watch_out.status.success(), "could not register signal");
    let info: Value = serde_json::from_slice(&watch_out.stdout)?;
    assert!(info["reader"].is_null());
    assert!(info.get("codex_idle_only").is_none());
    let id = info["id"].as_str().context("missing watch id")?.to_owned();

    // Hold the original-thread writer gate externally so the non-idle-only
    // worker is contended before sending any RPC bytes.
    let digest = hex::encode(Sha256::digest(tid.as_bytes()));
    let lock_path = home
        .join("Library/Application Support/Agent Wake")
        .join(format!("codex-writer-{digest}.lock"));
    let lock_file = fs::File::options()
        .create(true)
        .append(true)
        .open(&lock_path)?;
    lock_file.try_lock()?;

    checked(aw().args(["emit", &id, "--generation", "1"]))?;
    wait_until(|| {
        checked(aw().args(["show", &id]))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|w| w["phase"] == "dispatching")
    })?;
    thread::sleep(Duration::from_millis(500));

    let stopped = Instant::now();
    // SAFETY: positive PID of our own unreaped child.
    assert_eq!(
        unsafe { libc::kill(service.0.id() as i32, libc::SIGTERM) },
        0
    );
    ensure!(service.0.wait()?.success());
    assert!(
        stopped.elapsed() < Duration::from_secs(4),
        "SIGTERM hung on contended non-idle-only writer gate ({:?})",
        stopped.elapsed()
    );
    let deferred: Value = serde_json::from_slice(&checked(aw().args(["show", &id]))?)?;
    assert_eq!(deferred["phase"], "armed");
    assert_eq!(deferred["emitted"], true);

    // Release the lock and restart the listener: delivery now completes cleanly.
    lock_file.unlock()?;
    drop(lock_file);
    let mut restarted = Running(aw().arg("serve").spawn()?);
    reply(next(&format!("Agent Wake | {id} | 1."))?)?;
    let done: Value =
        serde_json::from_slice(&checked(aw().args(["await", &id, "--timeout", "15"]))?)?;
    assert_eq!(done["state"], "resumed");
    ensure!(restarted.0.wait()?.success());
    model.join().unwrap()?;
    checked(aw().args(["finish", &id, "--generation", "1"]))?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn transient_sqlite_outage_recovers_without_needs_host_or_uncertain() -> Result<()> {
    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..2 {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "missing {expected}");
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let tid = seed_thread.join().unwrap()?;
    let aw = || command(&home, Path::new(AW));
    checked(aw().args(["codex-delivery", "background"]))?;
    let (id, mut service) = arm(&home, &tid, "transient-sqlite")?;

    // Briefly move state_5.sqlite aside across emission so deliver() and the
    // first codex_background::send() attempt encounter a transient SQLite error,
    // then restore it and verify delivery recovers cleanly to resumed.
    let db_path = home.join(".codex/state_5.sqlite");
    let backup = home.join(".codex/state_5.sqlite.tmp");
    fs::rename(&db_path, &backup)?;
    checked(aw().args(["emit", &id, "--generation", "1"]))?;
    wait_until(|| {
        checked(aw().args(["show", &id]))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|w| w["phase"] == "dispatching")
    })?;
    thread::sleep(Duration::from_millis(400));
    let during_outage: Value = serde_json::from_slice(&checked(aw().args(["show", &id]))?)?;
    assert_eq!(
        during_outage["phase"], "dispatching",
        "transient SQLite error must retry instead of failing to {}",
        during_outage["phase"]
    );
    fs::rename(&backup, &db_path)?;

    respond(
        next(&format!("Agent Wake | {id} | 1."))?,
        "AGENT_WAKE_SILENT",
    )?;
    let done: Value =
        serde_json::from_slice(&checked(aw().args(["await", &id, "--timeout", "15"]))?)?;
    assert_eq!(done["state"], "resumed");
    ensure!(service.0.wait()?.success());
    model.join().unwrap()?;
    checked(aw().args(["finish", &id, "--generation", "1"]))?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn sigterm_during_background_outbox_publication_preserves_outbox() -> Result<()> {
    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..4 {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "missing {expected}");
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let tid = seed_thread.join().unwrap()?;
    let aw = || command(&home, Path::new(AW));
    checked(aw().args(["codex-delivery", "background"]))?;
    let (id, mut service) = arm_with(&home, &tid, "sigterm-outbox", &["--codex-idle-only"])?;
    let mut desktop = Desktop::open(&home, &cli)?;
    let turn = desktop.start(&tid)?;
    let human = next("HUMAN_INPUT")?;

    checked(aw().args(["emit", &id, "--generation", "1"]))?;
    let handler = next(&format!("Agent Wake | {id} | 1."))?;
    respond(handler, "OUTBOX_SURVIVES_SIGTERM")?;
    let outbox = home.join("Library/Application Support/Agent Wake/codex-outbox");
    wait_until(|| fs::read_dir(&outbox).is_ok_and(|d| d.count() == 1))?;

    // Send real SIGTERM while the outbox publisher is retrying against the
    // occupied desktop thread: service must exit cleanly and keep the report
    // in codex-outbox rather than promoting it to codex-result-*.
    let stopped = Instant::now();
    // SAFETY: positive PID of our own unreaped child.
    assert_eq!(
        unsafe { libc::kill(service.0.id() as i32, libc::SIGTERM) },
        0
    );
    ensure!(service.0.wait()?.success());
    assert!(
        stopped.elapsed() < Duration::from_secs(5),
        "SIGTERM hung during outbox publication ({:?})",
        stopped.elapsed()
    );
    assert_eq!(fs::read_dir(&outbox)?.count(), 1);
    assert!(
        !fs::read_dir(home.join("Library/Application Support/Agent Wake"))?
            .any(|r| r.is_ok_and(|e| e.file_name().to_string_lossy().starts_with("codex-result-")))
    );

    // Finish the human turn, release desktop, and restart the listener:
    // the preserved outbox report now delivers cleanly.
    reply(human)?;
    desktop.completed(&turn)?;
    drop(desktop);
    let mut restarted = Running(aw().arg("serve").spawn()?);
    respond(next("OUTBOX_SURVIVES_SIGTERM")?, "OUTBOX_SURVIVES_SIGTERM")?;
    ensure!(restarted.0.wait()?.success());
    model.join().unwrap()?;
    assert_eq!(fs::read_dir(&outbox)?.count(), 0);
    assert!(
        !fs::read_dir(home.join("Library/Application Support/Agent Wake"))?
            .any(|r| r.is_ok_and(|e| e.file_name().to_string_lossy().starts_with("codex-result-")))
    );
    checked(aw().args(["finish", &id, "--generation", "1"]))?;
    Ok(())
}

#[test]
#[ignore = "optional, needs installed Codex CLI with app-server support"]
fn sigterm_during_host_events_idle_only_wait_defers_cleanly() -> Result<()> {
    let (_tmp, home, cli, listener) = fixture()?;
    let (send, receive) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for _ in 0..3 {
            let (stream, _) = listener.accept()?;
            send.send((request(&stream)?, stream))?;
        }
        Ok(())
    });
    let next = |expected: &str| -> Result<TcpStream> {
        let (body, stream) = receive.recv_timeout(Duration::from_secs(12))?;
        ensure!(body.contains(expected), "missing {expected}");
        ensure!(!body.contains("FIXTURE_SKILL_ONLY"));
        Ok(stream)
    };
    let seed_thread = thread::spawn({
        let (home, cli) = (home.clone(), cli.clone());
        move || seed(&home, &cli)
    });
    reply(next("LOCAL_SEED")?)?;
    let tid = seed_thread.join().unwrap()?;
    let aw = || command(&home, Path::new(AW));

    // arm_with registers inside home/Documents (protected folder), so delivery
    // runs inside a detached host-events process (reader > 0).
    let (id, mut service) = arm_with(&home, &tid, "host-events-sigterm", &["--codex-idle-only"])?;
    let initial: Value = serde_json::from_slice(&checked(aw().args(["show", &id]))?)?;
    let reader = initial["reader"]
        .as_u64()
        .context("expected detached host-events reader")? as u32;

    // Hold the thread busy so host-events parks pre-submission in codex::send().
    let mut desktop = Desktop::open(&home, &cli)?;
    let turn = desktop.start(&tid)?;
    let human = next("HUMAN_INPUT")?;
    checked(aw().args(["emit", &id, "--generation", "1"]))?;
    wait_until(|| {
        checked(aw().args(["show", &id]))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|w| w["phase"] == "dispatching")
    })?;
    thread::sleep(Duration::from_millis(600));

    // Simulate logout/shutdown: SIGTERM both the listener and the detached
    // host-events process. host-events must wake immediately and defer cleanly
    // to armed+emitted instead of dying mid-dispatching (which causes uncertain).
    let stopped = Instant::now();
    // SAFETY: positive PIDs of our own test processes.
    assert_eq!(
        unsafe { libc::kill(service.0.id() as i32, libc::SIGTERM) },
        0
    );
    ensure!(service.0.wait()?.success());
    assert_eq!(unsafe { libc::kill(reader as i32, libc::SIGTERM) }, 0);
    wait_until(|| agent_wake::process::birth(reader).is_err())?;
    assert!(
        stopped.elapsed() < Duration::from_secs(5),
        "SIGTERM hung on detached host-events idle-only delivery ({:?})",
        stopped.elapsed()
    );
    let deferred: Value = serde_json::from_slice(&checked(aw().args(["show", &id]))?)?;
    assert_eq!(deferred["phase"], "armed");
    assert_eq!(deferred["emitted"], true);

    // Restarting the listener spawns a fresh host-events reader and delivers
    // cleanly once the thread becomes idle, never marking the watch uncertain.
    let mut restarted = Running(aw().arg("serve").spawn()?);
    reply(human)?;
    desktop.completed(&turn)?;
    drop(desktop);
    reply(next(&format!("Agent Wake | {id} | 1."))?)?;
    let done: Value =
        serde_json::from_slice(&checked(aw().args(["await", &id, "--timeout", "15"]))?)?;
    assert_eq!(done["state"], "resumed");
    ensure!(restarted.0.wait()?.success());
    model.join().unwrap()?;
    checked(aw().args(["finish", &id, "--generation", "1"]))?;
    Ok(())
}
