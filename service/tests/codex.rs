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

fn reply(mut stream: TcpStream) -> Result<()> {
    let s = concat!(
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_local\"}}\n\n",
        "data: {\"type\":\"response.output_item.done\",\"item\":{\"id\":\"msg_local\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"ACK\"}]}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_local\",\"status\":\"completed\",\"output\":[]}}\n\n"
    );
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
    reply(first)?;
    ensure!(
        !pending.status.success() && job["phase"] == "dispatching",
        "second event handed to temporary writer: {}",
        job["phase"]
    );
    reply(recv(&format!("Agent Wake | {id} | 2."))?)?;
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
