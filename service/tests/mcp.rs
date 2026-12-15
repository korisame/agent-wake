//! Use real pipes, two independent clients and real watch files in a private HOME.
mod support;
use agent_wake::events::Events;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};
use support::{Service, command, run};

fn setup(home: &Path) -> Result<(Service, String)> {
    let (service, watch) = support::first(
        home,
        &["watch", "--target", "wait", "signal", "private-label"],
    )?;
    // Keep this test listener alive after a match. Real installs are relaunched
    // by launchd when a new pending job appears.
    run(home, &["watch", "--target", "wait", "signal", "anchor"])?;
    Ok((
        service,
        watch["id"].as_str().context("missing ID")?.to_owned(),
    ))
}
struct Client {
    child: Child,
    tx: Option<ChildStdin>,
    rx: BufReader<ChildStdout>,
    modern: bool,
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Client {
    fn start(home: &Path, id: &str, modern: bool, timeout: &str) -> Result<Self> {
        Self::with_args(
            home,
            &["mcp", "--id", id, "--generation", "1", "--timeout", timeout],
            modern,
        )
    }
    fn with_args(home: &Path, args: &[&str], modern: bool) -> Result<Self> {
        let mut child = command(home, args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let tx = child.stdin.take();
        let rx = BufReader::new(child.stdout.take().unwrap());
        let mut result = Self {
            child,
            tx,
            rx,
            modern,
        };
        if modern {
            result.send(json!(1), "server/discover", json!({}))?;
            let reply = result.read(1)?;
            assert_eq!(reply["result"]["supportedVersions"][0], "2026-07-28");
            assert_eq!(reply["result"]["resultType"], "complete");
            assert_eq!(reply["result"]["cacheScope"], "private");
        } else {
            result.send(json!(1),"initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"0"}}))?;
            assert_eq!(result.read(1)?["result"]["protocolVersion"], "2025-11-25");
            result.send(Value::Null, "notifications/initialized", json!({}))?;
        }
        Ok(result)
    }
    fn send(&mut self, id: Value, method: &str, mut params: Value) -> Result<()> {
        if self.modern && !id.is_null() {
            params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}})
        }
        let mut v = json!({"method":method,"jsonrpc":"2.0","params":params});
        if !id.is_null() {
            v["id"] = id
        }
        writeln!(self.tx.as_mut().unwrap(), "{v}")?;
        Ok(())
    }
    fn call(&mut self, id: u64) -> Result<()> {
        self.send(
            json!(id),
            "tools/call",
            json!({"name":"wait_for_event","arguments":{}}),
        )
    }
    fn read(&mut self, id: u64) -> Result<Value> {
        if self.rx.buffer().is_empty() {
            let ev = Events::new()?;
            ev.readable(self.rx.get_ref())?;
            ensure!(ev.wait(Duration::from_secs(5))?, "no MCP response");
        }
        let mut line = String::new();
        ensure!(self.rx.read_line(&mut line)? > 0, "closed MCP output");
        assert!(
            !line.contains("private-label")
                && !line.contains("Application Support")
                && !line.contains("cursor")
        );
        let v: Value = serde_json::from_str(&line)?;
        assert_eq!(v["id"], id);
        Ok(v)
    }
    fn expect(&mut self, id: u64, state: &str) -> Result<()> {
        let r = self.read(id)?;
        assert_eq!(r["result"]["isError"], state != "matched");
        let text = r["result"]["content"][0]["text"]
            .as_str()
            .context("no text")?;
        assert_eq!(
            serde_json::from_str::<Value>(text)?,
            json!({"state":state,"generation":1,"ending":null})
        );
        Ok(())
    }
    fn eof(&mut self) -> Result<()> {
        drop(self.tx.take());
        let start = Instant::now();
        while self.child.try_wait()?.is_none() {
            ensure!(
                start.elapsed() < Duration::from_secs(2),
                "orphaned MCP server"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        ensure!(self.child.wait()?.success());
        Ok(())
    }
}
const CLIENTS: &[&str] = &[
    "codex",
    "hermes",
    "agy",
    "claude",
    "grok",
    "gemini",
    "copilot",
    "opencode-v1",
    "opencode-v2",
    "stdio",
];

fn assert_config(client: &str, text: &str, exe: &Path, args: &[&str], outer: u64) -> Result<()> {
    assert_eq!(text.lines().count(), 1);
    assert!(!text.contains("private-label"));
    if matches!(client, "codex" | "grok") {
        assert_eq!(
            text.trim(),
            format!(
                "mcp_servers.agent_wake={{command={},args={},tool_timeout_sec={outer}}}",
                json!(exe),
                json!(args)
            )
        );
        return Ok(());
    }
    let value: Value = serde_json::from_str(text)?;
    let mut entry = json!({"command":exe, "args":args});
    let expected = match client {
        "hermes" => {
            entry["timeout"] = json!(outer);
            json!({"mcp_servers":{"agent_wake":entry}})
        }
        "opencode-v1" | "opencode-v2" => {
            let command: Vec<_> = std::iter::once(exe.to_str().unwrap())
                .chain(args.iter().copied())
                .collect();
            if client == "opencode-v1" {
                json!({"mcp":{"agent_wake":{"command":command,"type":"local","timeout":outer*1000}}})
            } else {
                json!({"mcp":{"servers":{"agent_wake":{
                    "command":command,"type":"local","codemode":false,"timeout":{"execution":outer*1000}
                }}}})
            }
        }
        _ => {
            match client {
                "agy" => entry["timeoutSeconds"] = json!(outer),
                "gemini" => {
                    entry["timeout"] = json!(outer * 1000);
                    entry["includeTools"] = json!(["wait_for_event"]);
                }
                "copilot" => {
                    entry["type"] = json!("stdio");
                    entry["tools"] = json!(["wait_for_event"]);
                }
                "claude" | "stdio" => (),
                _ => panic!("missing configuration test for {client}"),
            }
            json!({"mcpServers":{"agent_wake":entry}})
        }
    };
    assert_eq!(
        value, expected,
        "wrong scope or client settings for {client}"
    );
    Ok(())
}

#[test]
fn scoped_settings_are_arguments_only_and_reject_stale_generations() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let h = temp.path();
    let (_svc, id) = setup(h)?;
    let exe = Path::new(env!("CARGO_BIN_EXE_agent-wake")).canonicalize()?;
    let settings = |client: &str, g: &str| {
        command(
            h,
            &[
                "mcp",
                "--id",
                &id,
                "--generation",
                g,
                "--timeout",
                "27",
                "--config",
                client,
            ],
        )
        .output()
    };
    for &client in CLIENTS {
        let out = settings(client, "1")?;
        ensure!(out.status.success());
        let data = String::from_utf8(out.stdout)?;
        let args = ["mcp", "--id", &id, "--generation", "1", "--timeout", "27"];
        assert_config(client, &data, &exe, &args, 42)?;
        let stale = settings(client, "2")?;
        assert!(!stale.status.success() && stale.stdout.is_empty());
    }
    assert_eq!(run(h, &["show", &id])?["phase"], "armed");
    Ok(())
}

#[test]
fn client_config_keeps_paths_literal_and_rejects_expansion() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let h = temp.path();
    let (_svc, id) = setup(h)?;
    let args = [
        "mcp",
        "--id",
        &id,
        "--generation",
        "1",
        "--timeout",
        "86400",
    ];
    let copy = |name: &str| -> Result<_> {
        let path = h.join(name);
        std::fs::copy(env!("CARGO_BIN_EXE_agent-wake"), &path)?;
        Ok(path.canonicalize()?)
    };
    let config = |name: &Path, client: &str| {
        Command::new(name)
            .current_dir(h)
            .env_clear()
            .env("HOME", h)
            .args(args)
            .args(["--config", client])
            .output()
    };
    let exe = copy("Agent \"Wake\" + demo")?;
    let variable = copy("Agent $HOME")?;
    for &client in CLIENTS {
        let ok = config(&exe, client)?;
        ensure!(ok.status.success());
        assert_config(client, &String::from_utf8(ok.stdout)?, &exe, &args, 86415)?;
        let no = config(&variable, client)?;
        ensure!(!no.status.success() && no.stdout.is_empty());
    }
    for name in ["{file:settings}", "{env:HOME}"] {
        let exe = copy(name)?;
        for client in ["opencode-v1", "opencode-v2"] {
            let no = config(&exe, client)?;
            ensure!(!no.status.success() && no.stdout.is_empty());
        }
    }
    assert_eq!(run(h, &["show", &id])?["phase"], "armed");
    Ok(())
}

#[test]
fn scoped_cancel_and_concurrent_clients_only_observe_their_generation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let h = tmp.path();
    let (_service, id) = setup(h)?;
    let mut a = Client::start(h, &id, false, "60")?;
    let mut b = Client::start(h, &id, true, "60")?;
    for c in [&mut a, &mut b] {
        c.send(json!(2), "tools/list", json!({}))?;
        let v = c.read(2)?;
        assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 1);
        assert_eq!(v["result"]["tools"][0]["annotations"]["readOnlyHint"], true);
        c.send(
            json!(3),
            "tools/call",
            json!({"name":"wait_for_event","arguments":{"id":"a different watch"}}),
        )?;
        assert_eq!(c.read(3)?["error"]["code"], -32602);
        c.call(4)?;
        c.send(json!(5), "ping", json!({}))?;
        c.read(5)?;
    }
    a.send(
        Value::Null,
        "notifications/cancelled",
        json!({"requestId":4}),
    )?;
    a.call(6)?;
    a.call(7)?;
    assert!(a.read(7)?["error"].is_object());
    run(h, &["emit", &id, "--generation", "1"])?;
    a.expect(6, "matched")?;
    b.expect(4, "matched")?;
    assert_eq!(run(h, &["show", &id])?["phase"], "matched");
    run(h, &["rearm", &id, "--generation", "1"])?;
    a.call(8)?;
    a.expect(8, "unavailable")?;
    assert!(run(h, &["mcp", "--id", &id, "--generation", "1"]).is_err());
    a.eof()?;
    b.eof()?;
    run(h, &["cancel", &id, "--generation", "2"])?;
    Ok(())
}
#[test]
fn timeout_and_eof_never_cancel_a_watch() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let h = tmp.path();
    let (_service, id) = setup(h)?;
    let mut client = Client::start(h, &id, true, "1")?;
    client.call(2)?;
    client.expect(2, "timeout")?;
    client.call(3)?;
    client.send(json!(4), "ping", json!({}))?;
    client.read(4)?;
    client.eof()?;
    assert_eq!(run(h, &["show", &id])?["phase"], "armed");
    run(h, &["finish", &id, "--generation", "1"])?;
    Ok(())
}

impl Client {
    fn set_reply(&mut self, request: u64, mode: &str, state: &str) -> Result<Value> {
        let reply = self.read(request)?;
        let result = &reply["result"];
        assert_eq!(result["isError"], state != "matched");
        let text = result["content"][0]["text"]
            .as_str()
            .context("missing MCP report")?;
        let report: Value = serde_json::from_str(text)?;
        assert_eq!(report["state"], state);
        assert_eq!(report["mode"], mode);
        assert_eq!(report.as_object().unwrap().len(), 3);
        for (i, item) in report["items"].as_array().unwrap().iter().enumerate() {
            assert_eq!(item["slot"], i + 1);
            assert_eq!(item["generation"], 1);
            assert_eq!(item.as_object().unwrap().len(), 4);
        }
        Ok(report)
    }
    fn wait_then_ping(&mut self) -> Result<()> {
        self.call(2)?;
        self.send(json!(3), "ping", json!({}))?;
        let reply = self.read(3)?;
        ensure!(reply["result"].is_object());
        Ok(())
    }
}

#[test]
fn wait_sets_share_events_without_consumption_or_scope_expansion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let (_svc, one) = setup(h)?;
    let other = run(
        h,
        &["watch", "--target", "wait", "signal", "private-label-2"],
    )?;
    let two = other["id"].as_str().context("second id")?;
    let a = format!("{one}@1");
    let b = format!("{two}@1");
    let mut any = Client::with_args(h, &["mcp-set", "--mode", "any", &a, &b], false)?;
    let mut all = Client::with_args(h, &["mcp-set", "--mode", "all", &b, &a], true)?;
    any.send(
        json!(9),
        "tools/call",
        json!({"name":"wait_for_event","arguments":{"mode":"all","slot":2}}),
    )?;
    assert_eq!(any.read(9)?["error"]["code"], -32602);
    any.wait_then_ping()?;
    all.wait_then_ping()?;
    run(
        h,
        &["emit", two, "--generation", "1", "--ending", "interrupted"],
    )?;
    let event = any.set_reply(2, "any", "matched")?;
    assert_eq!(
        event["items"],
        json!([
            {"slot":1,"generation":1,"state":"pending","ending":null},
            {"slot":2,"generation":1,"state":"matched","ending":"interrupted"}
        ])
    );
    all.send(json!(4), "ping", json!({}))?;
    assert!(all.read(4)?["result"].is_object());
    run(h, &["emit", &one, "--generation", "1"])?;
    let both = all.set_reply(2, "all", "matched")?;
    assert_eq!(both["items"][0]["ending"], "interrupted");
    assert_eq!(both["items"][1]["state"], "matched");
    assert!(!both.to_string().contains(&one) && !both.to_string().contains(two));
    any.eof()?;
    all.eof()?;
    for id in [&one, two] {
        assert_eq!(run(h, &["show", id])?["phase"], "matched");
        run(h, &["finish", id, "--generation", "1"])?;
    }
    Ok(())
}

#[test]
fn changed_ready_slot_or_removed_pending_slot_interrupts_the_whole_set() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let (_svc, one) = setup(h)?;
    let other = run(
        h,
        &["watch", "--target", "wait", "signal", "private-label-2"],
    )?;
    let two = other["id"].as_str().context("second id")?;
    let a = format!("{one}@1");
    let b = format!("{two}@1");
    run(h, &["emit", &one, "--generation", "1"])?;
    let mut all = Client::with_args(h, &["mcp-set", "--mode", "all", &a, &b], true)?;
    all.wait_then_ping()?;
    run(h, &["rearm", &one, "--generation", "1"])?;
    let report = all.set_reply(2, "all", "blocked")?;
    assert_eq!(report["items"][0]["state"], "unavailable");
    assert_eq!(report["items"][1]["state"], "pending");
    all.eof()?;
    let second = format!("{one}@2");
    let mut any = Client::with_args(h, &["mcp-set", "--mode", "any", &second, &b], false)?;
    any.wait_then_ping()?;
    run(h, &["finish", two, "--generation", "1"])?;
    let r = any.read(2)?;
    assert_eq!(r["result"]["isError"], true);
    let value: Value = serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(value["state"], "blocked");
    assert_eq!(
        value["items"][0],
        json!({"slot":1,"generation":2,"state":"pending","ending":null})
    );
    assert_eq!(value["items"][1]["state"], "unavailable");
    any.eof()?;
    assert_eq!(run(h, &["show", &one])?["phase"], "armed");
    Ok(())
}

#[test]
fn group_configs_pin_order_mode_and_deadline_and_can_launch_the_same_scope() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let h = tmp.path();
    let (_svc, one) = setup(h)?;
    let other = run(
        h,
        &["watch", "--target", "wait", "signal", "private-label-2"],
    )?;
    let a = format!("{one}@1");
    let b = format!("{}@1", other["id"].as_str().unwrap());
    let args = ["mcp-set", "--mode", "any", "--timeout", "1", &b, &a];
    let exe = Path::new(env!("CARGO_BIN_EXE_agent-wake")).canonicalize()?;
    for &client in CLIENTS {
        let out = command(h, &args).args(["--config", client]).output()?;
        ensure!(out.status.success());
        let text = String::from_utf8(out.stdout)?;
        assert_config(client, &text, &exe, &args, 16)?;
    }
    let mut client = Client::with_args(h, &args, true)?;
    client.call(2)?;
    let r = client.set_reply(2, "any", "timeout")?;
    assert_eq!(r["items"][1]["state"], "pending");
    client.call(3)?;
    client.eof()?;
    assert_eq!(run(h, &["show", &one])?["phase"], "armed");
    Ok(())
}

#[test]
fn stalled_counter_never_looks_like_an_inbox_match() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir()?;
    let h = temp.path();
    run(h, &["list"])?;
    let make_receipt = |stalled: bool| -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let mut source: agent_wake::sources::Source = serde_json::from_value(json!({
            "kind":"web_badge", "pid":17, "origin":"https://example.org",
            "path":"/inbox", "label":"Inbox", "role":"link", "unique_window":true,
            "title_label":"Messages", "title_idle_seconds":300
        }))?;
        source.normalize()?;
        let job = json!({
            "id":id, "session":"", "target":"wait", "cwd":h,
            "source":source,
            "cursor":{"position":0, "binding":"private-binding", "stamp":"private-stamp",
                "last":null, "badge":{"count":4, "stalled":stalled, "available":!stalled}},
            "since":5, "until":null, "phase":"matched", "emitted":true,
            "generation":1, "worker":0, "changed":20, "attempts":0, "retry":0,
            "fault":null, "reader":null
        });
        let file = h
            .join("Library/Application Support/Agent Wake/results")
            .join(&id);
        fs::write(&file, serde_json::to_vec(&job)?)?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
        Ok(id)
    };
    let stale = make_receipt(true)?;
    let good = make_receipt(false)?;
    let first = format!("{stale}@1");
    let second = format!("{good}@1");
    for (id, state) in [(&good, "matched"), (&stale, "unavailable")] {
        let mut client = Client::start(h, id, true, "5")?;
        client.call(4)?;
        client.expect(4, state)?;
        client.eof()?;
    }
    for mode in ["any", "all"] {
        let mut client =
            Client::with_args(h, &["mcp-set", "--mode", mode, &first, &second], false)?;
        client.call(4)?;
        let report = client.set_reply(4, mode, "blocked")?;
        client.eof()?;
        assert_eq!(report["items"][0]["state"], "unavailable");
        assert_eq!(report["items"][1]["state"], "matched");
        let out = command(
            h,
            &[
                "await-set",
                "--mode",
                mode,
                "--timeout",
                "0",
                &first,
                &second,
            ],
        )
        .output()?;
        ensure!(!out.status.success());
        assert_eq!(serde_json::from_slice::<Value>(&out.stdout)?, report);
    }
    let out = command(
        h,
        &[
            "await",
            &stale,
            "--generation",
            "1",
            "--timeout",
            "0",
            "--finish",
        ],
    )
    .output()?;
    ensure!(!out.status.success());
    let visible = run(h, &["dashboard"])?;
    let recent = visible["recent"].as_array().unwrap();
    assert_eq!(recent.len(), 2);
    for entry in recent {
        if entry["id"] == stale {
            assert_eq!(entry["issue"], "counter_stalled");
        } else {
            assert_eq!(entry["id"], good);
            assert!(entry["issue"].is_null());
        }
    }
    let health = command(h, &["doctor", "--service-only"]).output()?;
    assert_eq!(
        serde_json::from_slice::<Value>(&health.stdout)?["stalled_web_badges"],
        1
    );
    ensure!(!visible.to_string().contains("private-"));
    Ok(())
}
