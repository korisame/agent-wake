//! Double opt-in. A real Safari window, a real Codex CLI and a loopback-only
//! synthetic page and model. Never operates on a user's account or real login.
use super::*;

const OPEN: &str = r#"
on run args
  if not (application "Safari" is running) then error "Start Safari first"
  set href to item 1 of args
  set reserved to item 2 of args as integer
  tell application "Safari"
    if reserved > 0 then
      set w to (first window whose id is reserved)
      if (count of tabs of w) is not 1 or (URL of tab 1 of w) is not "about:blank" then error "Use a reserved empty test window"
      set URL of tab 1 of w to href
      return reserved
    end if
    set previous to id of every window
    make new document with properties {URL:href}
    repeat 40 times
      repeat with wid in (id of every window)
        set candidate to wid as integer
        if candidate is not in previous then
          try
            set w to (first window whose id is candidate)
            considering case
              if (count of tabs of w) is 1 and (URL of tab 1 of w) is href then return candidate
            end considering
          end try
        end if
      end repeat
      delay 0.08
    end repeat
    error "Cannot identify the newly created test window"
  end tell
end run"#;

const CLOSE: &str = r#"
on run args
  if not (application "Safari" is running) then return "closed"
  set href to item 1 of args
  set wid to item 2 of args as integer
  set reserved to item 3 of args as integer
  set closing to false
  tell application "Safari"
    repeat 40 times
      try
        if (id of every window) does not contain wid then return "closed"
        set w to (first window whose id is wid)
        if (count of tabs of w) is not 1 then return "changed"
        if closing and reserved is wid and (URL of tab 1 of w) is "about:blank" then return "closed"
        if not closing then
          considering case
            if (URL of tab 1 of w) is not href then return "changed"
          end considering
          if reserved is wid then
            set URL of tab 1 of w to "about:blank"
          else
            close w
          end if
          set closing to true
        end if
      end try
      delay 0.08
    end repeat
    return "unconfirmed"
  end tell
end run"#;
struct Safari(String, String, String);
impl Safari {
    fn close(&mut self) -> Result<()> {
        if !self.1.is_empty() {
            let response = checked(
                Command::new("/usr/bin/osascript").args(["-e", CLOSE, &self.0, &self.1, &self.2]),
            )?;
            self.1.clear();
            ensure!(
                response == b"closed\n",
                "test window changed or cleanup not confirmed"
            );
        }
        Ok(())
    }
}
impl Drop for Safari {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

const PAGE: &str = r#"<!doctype html><meta charset="UTF-8">
<title>Agent Wake local test</title>
<h1>Local browser test</h1><p>No sign-in or interaction needed.</p>
<button id=pending>Waiting locally</button><section></section>
<script>
const output = document.querySelector('section'), p = document.getElementById('pending');
const events = new EventSource('./events');
events.onmessage = event => {
  if (event.data === 'next') { location.assign('LOCAL_DESTINATION'); return; }
  const active = event.data === 'ready';
  p.hidden = active;
  output.innerHTML = active ? '<button>Open test project</button>' :
    '<button disabled>Open test project</button><span>Open test project</span>';
};
</script>"#;

struct Page {
    origin: String,
    url: String,
    loaded: thread::JoinHandle<Result<TcpStream>>,
}
impl Page {
    fn open(self) -> Result<(String, Safari, TcpStream)> {
        let reserved = match std::env::var_os("AGENT_WAKE_TEST_SAFARI_WINDOW") {
            None => "0".to_owned(),
            Some(value) => {
                let id = value
                    .to_str()
                    .context("invalid test window")?
                    .parse::<u32>()?;
                ensure!((1..=i32::MAX as u32).contains(&id), "invalid test window");
                id.to_string()
            }
        };
        let id =
            checked(Command::new("/usr/bin/osascript").args(["-e", OPEN, &self.url, &reserved]))?;
        let window = Safari(self.url, String::from_utf8(id)?.trim().into(), reserved);
        Ok((
            self.origin,
            window,
            self.loaded.join().expect("page thread panicked")?,
        ))
    }
}
fn local_page(destination: Option<&Page>) -> Result<Page> {
    let http = TcpListener::bind("127.0.0.1:0")?;
    let origin = format!("http://{}", http.local_addr()?);
    let prefix = format!("/{}/", uuid::Uuid::new_v4());
    let url = format!("{origin}{prefix}test?discard_marker=fixture#ignored");
    let page = PAGE.replace("LOCAL_DESTINATION", destination.map_or("./", |p| &p.url));
    let loaded = thread::spawn(move || -> Result<TcpStream> {
        let events = agent_wake::events::Events::new()?;
        events.readable(&http)?;
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end && events.wait(end.saturating_duration_since(Instant::now()))? {
            let (mut client, _) = http.accept()?;
            client.set_read_timeout(Some(Duration::from_secs(2)))?;
            client.set_write_timeout(Some(Duration::from_secs(2)))?;
            let mut input = BufReader::new((&client).take(16384));
            let mut req = String::new();
            input.read_line(&mut req)?;
            if !req.starts_with(&format!("GET {prefix}")) {
                continue;
            }
            let mut correct_host = false;
            loop {
                let mut line = String::new();
                ensure!(input.read_line(&mut line)? > 0);
                if line == "\r\n" {
                    break;
                }
                correct_host |= line
                    .trim()
                    .eq_ignore_ascii_case(&format!("Host: {}", http.local_addr()?));
            }
            ensure!(correct_host);
            if req.starts_with(&format!("GET {prefix}events ")) {
                write!(
                    client,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n: waiting\n\n"
                )?;
                return Ok(client);
            }
            if req.starts_with(&format!("GET {prefix}test?discard_marker=fixture ")) {
                write!(
                    client,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{page}",
                    page.len()
                )?;
            }
        }
        anyhow::bail!("Safari did not load the synthetic event stream")
    });
    Ok(Page {
        origin,
        url,
        loaded,
    })
}

fn safari() -> Result<String> {
    let pid = String::from_utf8(checked(
        Command::new("/usr/bin/pgrep").args(["-x", "Safari"]),
    )?)?;
    let pid = pid.trim();
    ensure!(pid.parse::<u32>()? > 1);
    Ok(pid.to_string())
}

#[test]
#[ignore = "requires running Safari, Accessibility, Automation permission and installed Codex CLI"]
fn original_session_after_manual_return() -> Result<()> {
    let pid = safari()?;
    let (_tmp, h, cli, model) = fixture()?;
    let (events, received) = mpsc::channel();
    let server = thread::spawn(move || -> Result<()> {
        for wanted in ["LOCAL_SEED", "Agent Wake |"] {
            let (stream, _) = model.accept()?;
            let body = request(&stream)?;
            ensure!(body.contains(wanted), "unexpected model input");
            for marker in [
                "Waiting locally",
                "Open test project",
                "discard_marker",
                "Local browser test",
            ] {
                ensure!(!body.contains(marker), "page data in model request");
            }
            events.send(wanted)?;
            reply(stream)?;
        }
        Ok(())
    });
    let tid = seed(&h, &cli)?;
    assert_eq!(
        received.recv_timeout(Duration::from_secs(10))?,
        "LOCAL_SEED"
    );
    let (origin, mut window, mut changes) = local_page(None)?.open()?;
    let args = [
        "--pid",
        &pid,
        "--origin",
        &origin,
        "--unique-window",
        "--ready",
        "Open test project",
        "--pending",
        "Waiting locally",
    ];
    let check = [&["handoff-check"][..], &args].concat();
    wait_until(|| support::run(&h, &check).is_ok())?;
    let arm = [
        &["watch", "--target", "codex", "--session", &tid, "handoff"][..],
        &args,
    ]
    .concat();
    let (_service, registration) = support::first(&h, &arm)?;
    assert_eq!(registration["state"], "armed");
    let id = registration["id"].as_str().context("missing id")?;
    let state = support::run(&h, &["show", id])?.to_string();
    for marker in [
        "Waiting locally",
        "Open test project",
        "discard_marker",
        &origin,
    ] {
        ensure!(!state.contains(marker), "page data persisted");
    }
    write!(changes, "data: disabled\n\n")?;
    assert!(received.recv_timeout(Duration::from_millis(1100)).is_err());
    assert_eq!(support::run(&h, &["show", id])?["phase"], "armed");
    write!(changes, "data: ready\n\n")?;
    let result = support::run(&h, &["await", id, "--generation", "1", "--timeout", "20"])?;
    assert_eq!(result["session"], tid);
    assert_eq!(result["state"], "resumed");
    assert_eq!(
        received.recv_timeout(Duration::from_secs(1))?,
        "Agent Wake |"
    );
    server.join().expect("model thread panicked")?;
    let db = rusqlite::Connection::open_with_flags(
        h.join(".codex/state_5.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let history: String = db.query_row(
        "SELECT rollout_path FROM threads WHERE id=?1",
        [&tid],
        |row| row.get(0),
    )?;
    let mut inputs = Vec::new();
    for line in fs::read_to_string(history)?.lines() {
        let record: Value = serde_json::from_str(line)?;
        if record["type"] == "event_msg" && record["payload"]["type"] == "item_completed" {
            let item = &record["payload"]["item"];
            match item["type"].as_str() {
                Some("UserMessage") => inputs.push("user"),
                Some("FunctionCallOutput") if item["name"] == "agent_wake" => inputs.push("wake"),
                _ => {}
            }
        }
    }
    assert_eq!(
        inputs,
        ["user", "wake"],
        "extra user message or missing tool event"
    );
    assert_eq!(
        support::run(&h, &["handoff-verify", id, "--generation", "1"])?["state"],
        "ready"
    );
    support::run(&h, &["finish", id, "--generation", "1"])?;
    ensure!(
        !support::command(&h, &["show", id])
            .output()?
            .status
            .success()
    );
    window.close()?;
    Ok(())
}

#[test]
#[ignore = "requires running Safari, Accessibility and Automation permission"]
fn exact_return_origin_and_disabled_button() -> Result<()> {
    let pid = safari()?;
    for redirect in [false, true] {
        let tmp = tempfile::tempdir()?;
        let h = tmp.path();
        let destination = if redirect {
            Some(local_page(None)?)
        } else {
            None
        };
        let (origin, mut window, mut events) = local_page(destination.as_ref())?.open()?;
        let returned = destination.as_ref().map_or(&origin, |p| &p.origin);
        let mut args = vec![
            "--pid",
            &pid,
            "--unique-window",
            "--origin",
            returned,
            "--ready",
            "Open test project",
            "--pending",
            "Waiting locally",
        ];
        if redirect {
            args.extend(["--from-origin", &origin]);
        } else {
            write!(events, "data: disabled\n\n")?;
            args.push("--when-enabled");
        }
        let check = [&["handoff-check"][..], &args].concat();
        wait_until(|| support::run(h, &check).is_ok())?;
        let arm = [&["watch", "--target", "wait", "handoff"][..], &args].concat();
        let (_service, registration) = support::first(h, &arm)?;
        let id = registration["id"].as_str().context("missing id")?;
        ensure!(support::run(h, &arm)?["id"] == id);
        if let Some(target) = destination {
            write!(events, "data: ready\n\n")?;
            let early = support::command(h, &["await", id, "--timeout", "1"]).output()?;
            ensure!(
                !early.status.success(),
                "matched control at the wrong origin"
            );
            ensure!(support::run(h, &["show", id])?["phase"] == "armed");
            write!(events, "data: next\n\n")?;
            events = target.loaded.join().expect("target thread panicked")?;
            window.0 = target.url;
        }
        write!(events, "data: ready\n\n")?;
        ensure!(
            support::run(h, &["await", id, "--generation", "1", "--timeout", "7"])?["state"]
                == "matched"
        );
        ensure!(support::run(h, &["handoff-verify", id, "--generation", "1"])?["ok"] == true);
        write!(events, "data: disabled\n\n")?;
        wait_until(|| support::run(h, &["handoff-verify", id, "--generation", "1"]).is_err())?;
        ensure!(
            support::run(
                h,
                &[
                    "await",
                    id,
                    "--generation",
                    "1",
                    "--finish",
                    "--timeout",
                    "0"
                ]
            )
            .is_err()
        );
        assert_eq!(
            support::run(h, &["stop", id, "--generation", "1"])?["state"],
            "stopped"
        );
        window.close()?;
    }
    Ok(())
}
