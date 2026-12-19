//! Double opt-in. Safari or Codex Desktop, a real Codex CLI and a loopback-only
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
    set previous to get id of every window
    make new document with properties {URL:href}
    repeat 40 times
      -- Materialize Safari's list before iterating. A live object specifier
      -- for item N of id of every window can fail coercion after opening.
      set candidates to get id of every window
      repeat with wid in candidates
        try
          set candidate to (contents of wid) as integer
          if candidate is not in previous then
            set w to (first window whose id is candidate)
            considering case
              if (count of tabs of w) is 1 and (URL of tab 1 of w) is href then return candidate
            end considering
          end if
        end try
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
        set present to get id of every window
        if wid is not in present then return "closed"
        set w to first window whose id is wid
        set tabCount to count of tabs of w
        if closing and reserved is not wid and tabCount is 0 then
          -- Safari may retain a hidden, documentless shell after closing the
          -- exact test document. Never close that shell or any replacement.
          if (visible of w) is false and not (exists document of w) then return "closed"
        else
          if tabCount is not 1 then return "changed"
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
<div id=badges><input type=checkbox aria-label="Local unread 3"></div>
<a id=direct href='#inbox' aria-label="Direct messages">Inbox</a>
<script>
const output = document.querySelector('section'), p = document.getElementById('pending');
const badges = document.getElementById('badges'), original = location.pathname;
const events = new EventSource('./events');
events.onmessage = event => {
  if (event.data.startsWith('direct ')) {
    const count = event.data.split(' ')[1];
    document.getElementById('direct').setAttribute('aria-label',count==='0' ?
      'Direct messages' : 'Direct messages with notifications');
    document.title = count==='0' ? 'Agent Wake local test' : '('+count+') Agent Wake local test';
    return;
  }
  if (event.data.startsWith('badge ')) {
    const [,count,mode] = event.data.split(' ');
    const path = mode === 'wrong' ? './different' : original;
    if (location.pathname !== path) history.replaceState(null, '', path + location.search + location.hash);
    const node = badges.firstElementChild;
    while (badges.children.length > 1) badges.lastElementChild.remove();
    node.setAttribute('aria-label', 'Local unread ' + count);
    if (mode === 'loading') node.setAttribute('aria-label', 'Local unread');
    if (mode === 'ambiguous') badges.append(node.cloneNode());
    if (mode === 'replace') node.replaceWith(node.cloneNode());
    if (mode === 'rotate') {
      node.setAttribute('aria-label', 'Local unread, New messages');
      document.title = 'il test【' + count + '】Inbox ma';
      return;
    }
    if (mode !== 'silent') document.title = 'Agent Wake local test ' + count;
    return;
  }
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
        if std::env::var_os("AGENT_WAKE_TEST_OPEN_MANUALLY").is_some() {
            eprintln!(
                "Open the synthetic URL in the test browser. Close it after the test. {}",
                self.url
            );
            let stream = self.loaded.join().expect("page thread panicked")?;
            return Ok((
                self.origin,
                Safari(self.url, String::new(), String::new()),
                stream,
            ));
        }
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
    let prefix = format!("/{}/", uuid::Uuid::new_v4());
    serve_page(http, prefix, destination.map_or("./", |p| &p.url))
}
fn serve_page(http: TcpListener, prefix: String, destination: &str) -> Result<Page> {
    let origin = format!("http://{}", http.local_addr()?);
    let url = format!("{origin}{prefix}test?discard_marker=fixture#ignored");
    let timeout = if std::env::var_os("AGENT_WAKE_TEST_OPEN_MANUALLY").is_some() {
        120
    } else {
        // Safari can take more than ten seconds to create its first window.
        // This only bounds the fixture connection, never event detection.
        35
    };
    let page = PAGE.replace("LOCAL_DESTINATION", destination);
    let loaded = thread::spawn(move || -> Result<TcpStream> {
        let events = agent_wake::events::Events::new()?;
        events.readable(&http)?;
        let end = Instant::now() + Duration::from_secs(timeout);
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
        anyhow::bail!("browser did not load the synthetic event stream")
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

fn handoff_browser() -> Result<(String, bool)> {
    if let Ok(pid) = std::env::var("AGENT_WAKE_TEST_IAB_PID") {
        ensure!(
            std::env::var_os("AGENT_WAKE_TEST_OPEN_MANUALLY").is_some(),
            "the desktop test requires a manually opened tab"
        );
        agent_wake::handoff::Handoff::check_desktop(pid.parse()?)?;
        return Ok((pid, true));
    }
    Ok((safari()?, false))
}

#[test]
#[ignore = "requires running Safari, Accessibility and Automation permission"]
fn empty_inbox_link_and_numbered_title_wake_once() -> Result<()> {
    let pid = safari()?;
    let tmp = tempfile::tempdir()?;
    let h = tmp.path();
    let page = local_page(None)?;
    let path = page
        .url
        .strip_prefix(&page.origin)
        .unwrap()
        .split('?')
        .next()
        .unwrap()
        .to_owned();
    let (origin, mut window, mut changes) = page.open()?;
    let source = &[
        "web-badge",
        "--pid",
        &pid,
        "--origin",
        &origin,
        "--path",
        &path,
        "--unique-window",
        "--role",
        "link",
        "--label",
        "Direct messages",
        "--title-label",
        "Agent Wake local test",
    ][..];
    let test = [
        &["listen", "--timeout", "0"][..],
        source,
        &["--zero-on-bare-link"],
    ]
    .concat();
    wait_until(|| support::run(h, &test).is_ok_and(|v| v["count"] == 0))?;
    let strict = [&["listen", "--timeout", "0"][..], source].concat();
    ensure!(!support::command(h, &strict).output()?.status.success());
    let start = [
        &["listen", "--ready", "--timeout", "12"][..],
        source,
        &["--zero-on-bare-link"],
    ]
    .concat();
    let mut child = support::command(h, &start).stdout(Stdio::piped()).spawn()?;
    let mut input = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    input.read_line(&mut line)?;
    ensure!(serde_json::from_str::<Value>(&line)?["state"] == "listening");
    writeln!(changes, "data: direct 1\n")?;
    line.clear();
    input.read_line(&mut line)?;
    let out: Value = serde_json::from_str(&line)?;
    ensure!(child.wait()?.success() && out["state"] == "matched" && out["count"] == 1);
    ensure!(input.fill_buf()?.is_empty());
    window.close()?;
    Ok(())
}

#[test]
#[ignore = "requires a test browser, Accessibility and installed Codex CLI"]
fn original_session_after_manual_return() -> Result<()> {
    let (pid, iab) = handoff_browser()?;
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
    let mut args = vec![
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
    if iab {
        args.extend(["--codex-iab", "--reconcile-seconds", "2"]);
        support::run(&h, &["codex-delivery", "background"])?;
    }
    let check = [&["handoff-check"][..], &args].concat();
    wait_until(|| support::run(&h, &check).is_ok())?;
    let arm = [
        &["watch", "--target", "codex", "--session", &tid, "handoff"][..],
        &args,
    ]
    .concat();
    let mut cmd = support::command(&h, &arm);
    if iab {
        cmd.env("CODEX_THREAD_ID", &tid);
    }
    let (_service, registration) = support::first_command(&h, &mut cmd)?;
    assert_eq!(registration["state"], "armed");
    if iab {
        assert_eq!(registration["pin"], "codex-iab");
        assert_eq!(registration["codex_idle_only"], true);
    }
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
#[ignore = "requires a test browser and Accessibility"]
fn exact_return_origin_and_disabled_button() -> Result<()> {
    let (pid, iab) = handoff_browser()?;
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
        if iab {
            args.extend(["--codex-iab", "--reconcile-seconds", "2"]);
        }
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

fn sign_in_pages() -> Result<(TcpListener, String, Page)> {
    let http = TcpListener::bind("127.0.0.1:0")?;
    let prefix = format!("/{}/", uuid::Uuid::new_v4());
    let url = format!(
        "http://{}{prefix}test?discard_marker=fixture#ignored",
        http.local_addr()?
    );
    let login = serve_page(TcpListener::bind("127.0.0.1:0")?, prefix.clone(), &url)?;
    Ok((http, prefix, login))
}

#[test]
#[ignore = "requires running Safari, Accessibility and installed Codex CLI"]
fn registration_during_sign_in_wakes_codex_without_a_user_message() -> Result<()> {
    codex_sign_in(true)
}

#[test]
#[ignore = "requires running Safari, Accessibility and installed Codex CLI"]
fn sign_in_and_return_wake_the_same_codex_session_once_each() -> Result<()> {
    codex_sign_in(false)
}

fn codex_sign_in(already_at_login: bool) -> Result<()> {
    let pid = safari()?;
    let (_tmp, home, cli, listener) = fixture()?;
    let model = thread::spawn(move || -> Result<()> {
        let mut steps = vec![("LOCAL_SEED", "ACK")];
        if !already_at_login {
            steps.extend([
                (
                    "Verifica se il sito chiede ancora di accedere",
                    "SIGN_IN_PENDING",
                ),
                ("SIGN_IN_PENDING", "SIGN_IN_PENDING"),
            ]);
        }
        steps.extend([
            ("La casella è ricomparsa", "INBOX_CHECKED"),
            ("INBOX_CHECKED", "INBOX_CHECKED"),
        ]);
        for (marker, response) in steps {
            let (stream, _) = listener.accept()?;
            let payload = request(&stream)?;
            ensure!(payload.contains(marker), "unexpected delivery");
            for private in [
                "FIXTURE_SKILL_ONLY",
                "Local unread",
                "discard_marker",
                "127.0.0.1:",
            ] {
                ensure!(!payload.contains(private), "unexpected data in model input");
            }
            respond(stream, response)?;
        }
        Ok(())
    });
    let session = seed(&home, &cli)?;
    support::run(&home, &["codex-delivery", "background"])?;
    let (http, prefix, login) = sign_in_pages()?;
    let origin = format!("http://{}", http.local_addr()?);
    let path = format!("{prefix}test");
    let login_origin = login.origin.clone();
    let (start, redirect) = if already_at_login {
        (login, None)
    } else {
        (
            serve_page(http.try_clone()?, prefix.clone(), &login.url)?,
            Some(login),
        )
    };
    let (_, mut window, mut changes) = start.open()?;
    let (_service, watch) = support::first(
        &home,
        &[
            "watch",
            "--target",
            "codex",
            "--session",
            &session,
            "--codex-idle-only",
            "web-badge",
            "--pid",
            &pid,
            "--unique-window",
            "--origin",
            &origin,
            "--path",
            &path,
            "--role",
            "toggle",
            "--label",
            "Local unread",
            "--login-origin",
            &login_origin,
        ],
    )?;
    assert_eq!(watch["state"], "armed");
    let id = watch["id"].as_str().context("missing ID")?;
    let read = || support::run(&home, &["show", id]);
    let outbox_empty = || {
        fs::read_dir(home.join("Library/Application Support/Agent Wake/codex-outbox"))
            .is_ok_and(|mut v| v.next().is_none())
    };
    let generation = if let Some(login) = redirect {
        assert_eq!(read()?["cursor"]["badge"]["count"], 3);
        writeln!(changes, "data: next\n")?;
        changes = login.loaded.join().expect("login server panicked")?;
        window.0 = login.url;
        let event = support::command(
            &home,
            &["await", id, "--generation", "1", "--timeout", "20"],
        )
        .output()?;
        assert!(!event.status.success());
        let interruption: Value = serde_json::from_slice(&event.stdout)?;
        assert_eq!(interruption["state"], "resumed");
        assert_eq!(interruption["access"], "login_required");
        assert_eq!(interruption["session"], session);
        wait_until(outbox_empty)?;
        let waiting = support::run(&home, &["rearm", id, "--generation", "1"])?;
        assert_eq!(waiting["access"], "waiting_for_inbox");
        assert_eq!(waiting["state"], "armed");
        "2"
    } else {
        assert_eq!(watch["access"], "waiting_for_inbox");
        assert!(read()?["cursor"]["badge"]["count"].is_null());
        "1"
    };
    let destination = serve_page(http, prefix, "./")?;
    writeln!(changes, "data: next\n")?;
    let mut returned = destination.loaded.join().expect("target thread panicked")?;
    window.0 = destination.url;
    writeln!(returned, "data: badge 0 replace\n")?;
    let result = support::run(
        &home,
        &["await", id, "--generation", generation, "--timeout", "20"],
    )?;
    assert_eq!(result["state"], "resumed");
    assert_eq!(result["access"], "inbox_returned");
    assert_eq!(result["session"], session);
    assert_eq!(read()?["cursor"]["badge"]["count"], 0);
    model.join().expect("local model thread panicked")?;
    wait_until(outbox_empty)?;
    let mut desktop = Desktop::open(&home, &cli)?;
    desktop.empty(&session)?;
    let turns = desktop.call(
        "thread/turns/list",
        serde_json::json!({"threadId":session,"limit":5,"itemsView":"summary"}),
    )?;
    let mut expected = vec!["INBOX_CHECKED"];
    if !already_at_login {
        expected.push("SIGN_IN_PENDING");
    }
    let history = turns["data"].as_array().unwrap();
    assert_eq!(history.len(), expected.len() + 1);
    for (turn, marker) in history.iter().zip(expected) {
        let items = turn["items"].as_array().unwrap();
        assert!(items.iter().all(|i| i["type"] != "userMessage"));
        let replies: Vec<_> = items
            .iter()
            .filter(|i| i["type"] == "agentMessage")
            .map(|i| &i["text"])
            .collect();
        assert_eq!(replies, [marker]);
    }
    ensure!(
        support::command(&home, &["finish", id, "--generation", generation])
            .output()?
            .status
            .success()
    );
    window.close()?;
    Ok(())
}

#[test]
#[ignore = "requires running Safari and Accessibility with a disposable test window"]
fn inbox_sign_in_and_same_count_return() -> Result<()> {
    let pid = safari()?;
    let tmp = tempfile::tempdir()?;
    let h = tmp.path();
    let (http, prefix, login) = sign_in_pages()?;
    let path = format!("{prefix}test");
    let (origin, mut window, mut changes) =
        serve_page(http.try_clone()?, prefix.clone(), &login.url)?.open()?;
    let args = [
        "--pid",
        &pid,
        "--unique-window",
        "--origin",
        &origin,
        "--path",
        &path,
        "--role",
        "toggle",
        "--label",
        "Local unread",
        "--login-origin",
        &login.origin,
    ];
    let check = [&["web-badge-check"][..], &args].concat();
    let start = [&["watch", "--target", "wait", "web-badge"][..], &args].concat();
    let preview = support::run(h, &check)?;
    assert_eq!(preview["count"], 3);
    // Keep the isolated listener up across the one-shot wait results.
    let (_service, _anchor) =
        support::first(h, &["watch", "--target", "wait", "signal", "test-anchor"])?;
    let reg = support::run(h, &start)?;
    let id = reg["id"].as_str().context("missing id")?;
    let read = || support::run(h, &["show", id]);
    let resume = |generation| support::run(h, &["rearm", id, "--generation", generation]);
    let consume = |generation| {
        support::run(
            h,
            &["await", id, "--generation", generation, "--timeout", "9"],
        )
    };
    writeln!(changes, "data: next\n")?;
    let mut during = login.loaded.join().expect("login server panicked")?;
    window.0 = login.url;
    wait_until(|| read().is_ok_and(|j| j["phase"] == "matched"))?;
    assert_eq!(read()?["cursor"]["badge"]["access"], "login_required");
    assert_eq!(read()?["cursor"]["badge"]["count"], 3);
    assert!(consume("1").is_err());
    let waiting = resume("1")?;
    assert_eq!(waiting["access"], "waiting_for_inbox");
    assert_eq!(waiting["state"], "armed");
    let dashboard = support::run(h, &["dashboard"])?;
    let live = dashboard["active"]
        .as_array()
        .context("missing live rows")?;
    let row = live
        .iter()
        .find(|r| r["id"] == id)
        .context("missing inbox")?;
    assert_eq!(row["access"], "waiting_for_inbox");
    assert!(row["issue"].is_null());
    assert_eq!(support::run(h, &start)?["id"], id);
    assert!(support::run(h, &check)?["count"].is_null());
    assert!(resume("1").is_err());
    let returned = serve_page(http, prefix, "./")?;
    writeln!(during, "data: next\n")?;
    let mut after = returned.loaded.join().expect("inbox server panicked")?;
    window.0 = returned.url;
    assert_eq!(consume("2")?["access"], "inbox_returned");
    let dashboard = support::run(h, &["dashboard"])?;
    assert_eq!(dashboard["recent"][0]["access"], "inbox_returned");
    let state = read()?;
    assert_eq!(state["cursor"]["badge"]["count"], 3);
    assert!(state["cursor"]["badge"]["previous"].is_null());
    for private in [
        origin,
        login.origin,
        path,
        "Local unread".into(),
        "discard_marker".into(),
    ] {
        ensure!(
            !state.to_string().contains(&private),
            "raw selector retained"
        );
    }
    assert_eq!(resume("2")?["counter_available"], true);
    writeln!(after, "data: badge 4 replace\n")?;
    assert_eq!(consume("3")?["state"], "matched");
    let state = read()?;
    assert!(state["cursor"]["badge"]["access"].is_null());
    assert_eq!(state["cursor"]["badge"]["previous"], 3);
    assert_eq!(state["cursor"]["badge"]["count"], 4);
    ensure!(
        support::command(h, &["finish", id, "--generation", "3"])
            .output()?
            .status
            .success()
    );
    window.close()?;
    Ok(())
}

#[test]
#[ignore = "requires running Safari, Accessibility, test window and installed Codex CLI"]
fn web_badge_arrival_rearm_and_delivery() -> Result<()> {
    let pid = safari()?;
    let (_tmp, h, cli, model) = fixture()?;
    let page = local_page(None)?;
    let path = page
        .url
        .strip_prefix(&page.origin)
        .unwrap()
        .split('?')
        .next()
        .unwrap()
        .to_owned();
    let (origin, mut window, mut changes) = page.open()?;
    let args = [
        "--pid",
        &pid,
        "--origin",
        &origin,
        "--path",
        &path,
        "--unique-window",
        "--role",
        "toggle",
        "--label",
        "Local unread",
        "--title-label",
        "Inbox mail test",
    ];
    let check = [&["web-badge-check"][..], &args].concat();
    let arm = [&["watch", "--target", "wait", "web-badge"][..], &args].concat();
    wait_until(|| support::run(&h, &check).is_ok_and(|v| v["count"] == 3))?;
    let (worker, anchor) = support::first(
        &h,
        &["watch", "--target", "wait", "signal", "keep-test-service"],
    )?;
    let reg = support::run(&h, &arm)?;
    let id = reg["id"].as_str().context("missing id")?;
    let read = || support::run(&h, &["show", id]);
    assert_eq!(reg["state"], "armed");
    assert_eq!(support::run(&h, &arm)?["id"], id);
    let persisted = read()?.to_string();
    for text in [
        &origin,
        &path,
        "Local unread",
        "Inbox mail test",
        "discard_marker",
        "fixture",
    ] {
        ensure!(!persisted.contains(text), "unredacted browser state");
    }
    let old = read()?["worker"].clone();
    drop(worker);
    let _service = support::start(&h)?;
    wait_until(|| read().is_ok_and(|j| j["worker"] != old && j["phase"] == "armed"))?;
    let available = |want: bool| {
        wait_until(|| {
            read().is_ok_and(|j| j["cursor"]["badge"]["available"] == want && j["phase"] == "armed")
        })
    };
    for mode in ["wrong", "ambiguous", "loading"] {
        writeln!(changes, "data: badge 17 {mode}\n")?;
        available(false).with_context(|| format!("failed to reject {mode}"))?;
        assert_eq!(read()?["cursor"]["badge"]["count"], 3);
        writeln!(changes, "data: badge 3 replace\n")?;
        available(true).context("counter did not recover")?;
    }
    writeln!(changes, "data: badge 1 replace\n")?;
    wait_until(|| {
        read().is_ok_and(|j| j["cursor"]["badge"]["count"] == 1 && j["phase"] == "armed")
    })
    .context("drop was not recorded")?;
    writeln!(changes, "data: badge 5\n\ndata: badge 8\n")?;
    let consume = |generation| {
        support::run(
            &h,
            &["await", id, "--generation", generation, "--timeout", "9"],
        )
    };
    assert_eq!(consume("1")?["state"], "matched");
    let first = read()?;
    assert_eq!(first["cursor"]["badge"]["previous"], 1);
    assert_eq!(first["cursor"]["badge"]["count"], 8);
    writeln!(changes, "data: badge 9 rotate\n")?;
    let resume = |g| support::run(&h, &["rearm", id, "--generation", g]);
    assert_eq!(resume("1")?["generation"], 2);
    assert_eq!(consume("2")?["state"], "matched");
    assert_eq!(read()?["cursor"]["badge"]["count"], 9);
    assert!(resume("1").is_err());
    // A once-rotated title is now frozen at 9. No more DOM changes.
    let guard = |gen_id, seconds| {
        support::run(
            &h,
            &[
                "rearm",
                id,
                "--generation",
                gen_id,
                "--title-idle-seconds",
                seconds,
            ],
        )
    };
    assert!(guard("1", "30").is_err());
    assert!(guard("2", "29").is_err());
    assert_eq!(read()?["generation"], 2);
    let guarded = guard("2", "30")?;
    assert_eq!(guarded["state"], "armed");
    assert_eq!(guarded["generation"], 3);
    assert_eq!(read()?["source"]["title_idle_seconds"], 30);
    assert!(
        support::run(&h, &arm).is_err(),
        "guard cannot bypass duplicate protection"
    );
    let idle = support::command(
        &h,
        &[
            "await",
            id,
            "--generation",
            "3",
            "--timeout",
            "48",
            "--finish",
        ],
    )
    .output()?;
    assert!(!idle.status.success());
    let hint: serde_json::Value = serde_json::from_slice(&idle.stdout)?;
    assert_eq!(hint["counter_stalled"], true);
    assert_eq!(hint["counter_available"], false);
    let paused = read()?;
    assert_eq!(paused["cursor"]["badge"]["count"], 9);
    assert!(paused["cursor"]["badge"]["previous"].is_null());
    assert_eq!(paused["cursor"]["badge"]["stalled"], true);
    assert!(!paused.to_string().contains("Inbox mail test"));
    writeln!(changes, "data: badge 10 rotate\n")?;
    assert_eq!(guard("3", "0")?["generation"], 4);
    assert_eq!(consume("4")?["state"], "matched");
    let live = read()?;
    assert!(live["source"]["title_idle_seconds"].is_null());
    assert!(live["cursor"]["badge"]["stalled"].is_null());
    assert_eq!(live["cursor"]["badge"]["previous"], 9);
    assert_eq!(live["cursor"]["badge"]["count"], 10);
    // During review the visible count drops by one. A replacement arrives
    // before rearm, so both the old and the new reader would see ten.
    let reviewed = |generation, count| {
        support::run(
            &h,
            &[
                "rearm",
                id,
                "--generation",
                generation,
                "--reviewed-count",
                count,
            ],
        )
    };
    assert!(reviewed("3", "9").is_err());
    assert!(reviewed("4", "11").is_err());
    assert_eq!(read()?["generation"], 4);
    writeln!(changes, "data: badge 9 rotate\n")?;
    wait_until(|| support::run(&h, &check).is_ok_and(|v| v["count"] == 9))?;
    writeln!(changes, "data: badge 10 rotate\n")?;
    wait_until(|| support::run(&h, &check).is_ok_and(|v| v["count"] == 10))?;
    assert_eq!(reviewed("4", "9")?["generation"], 5);
    assert_eq!(consume("5")?["state"], "matched");
    let replacement = read()?;
    assert_eq!(replacement["cursor"]["badge"]["previous"], 9);
    assert_eq!(replacement["cursor"]["badge"]["count"], 10);
    support::run(&h, &["stop", id, "--generation", "5"])?;
    assert!(read().is_err());
    writeln!(changes, "data: badge 9 replace\n")?;
    let basic_check: Vec<_> = check[..check.len() - 2].to_vec();
    wait_until(|| support::run(&h, &basic_check).is_ok_and(|v| v["count"] == 9))?;

    let server = thread::spawn(move || -> Result<()> {
        for marker in ["LOCAL_SEED", "Agent Wake |"] {
            let (stream, _) = model.accept()?;
            let body = request(&stream)?;
            ensure!(body.contains(marker), "unexpected model input");
            for secret in [
                "Local unread",
                "Inbox mail test",
                "discard_marker",
                "Local browser test",
                "127.0.0.1:",
            ] {
                ensure!(!body.contains(secret), "page data leaked");
            }
            reply(stream)?;
        }
        Ok(())
    });
    let tid = seed(&h, &cli)?;
    let direct = [
        &["watch", "--target", "codex", "--session", &tid, "web-badge"][..],
        &args,
    ]
    .concat();
    let job = support::run(&h, &direct)?;
    let id = job["id"].as_str().context("missing direct ID")?;
    writeln!(changes, "data: badge 12 silent\n")?;
    // Distinguish a missing native notification from a slow CLI receipt.
    let direct_state = || support::run(&h, &["show", id]);
    wait_until(|| direct_state().is_ok_and(|j| j["cursor"]["badge"]["count"] == 12))
        .context("the silent counter change was not recorded")?;
    let result = support::run(&h, &["await", id, "--generation", "1", "--timeout", "45"])
        .with_context(|| {
            let phase = direct_state()
                .ok()
                .and_then(|v| v["phase"].as_str().map(str::to_owned));
            format!("the counter changed but the local client did not confirm delivery ({phase:?})")
        })?;
    assert_eq!(result["session"], tid);
    assert_eq!(result["state"], "resumed");
    server.join().expect("local model thread panicked")?;
    support::run(&h, &["finish", id, "--generation", "1"])?;
    support::run(
        &h,
        &[
            "stop",
            anchor["id"].as_str().context("anchor")?,
            "--generation",
            "1",
        ],
    )?;
    ensure!(
        support::command(&h, &["list", "--all"])
            .output()?
            .stdout
            .is_empty()
    );
    window.close()?;
    Ok(())
}
