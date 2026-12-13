//! Verify the desktop-owned thread path using the real Codex app-server,
//! synthetic Mail metadata and an isolated, unauthenticated loopback model.
use super::*;
use agent_wake::sources::App;
use rusqlite::Connection;
use serde_json::json;
use support::{first, run};

fn index(h: &Path) -> Result<Connection> {
    let path = App::Mail.db(h);
    fs::create_dir_all(path.parent().unwrap())?;
    let db = Connection::open(path)?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
        CREATE TABLE mailboxes(url TEXT);
        INSERT INTO mailboxes VALUES('imap://example/Inbox'),('imap://example/Other');
        CREATE TABLE addresses(address TEXT);
        INSERT INTO addresses VALUES('service@example.org'),('client@example.org');
        CREATE TABLE subjects(subject TEXT);
        INSERT INTO subjects VALUES('Settings updated'),('New job alert: fixture'),
        ('New job alert: another title'),('Decision available');
        CREATE TABLE messages(rowid INTEGER PRIMARY KEY AUTOINCREMENT,mailbox INTEGER DEFAULT 1,
        conversation_id INTEGER DEFAULT 42,sender INTEGER DEFAULT 1,subject INTEGER DEFAULT 1,
        deleted INTEGER DEFAULT 0,date_received INTEGER DEFAULT 1,message_id INTEGER DEFAULT 0,
        global_message_id INTEGER DEFAULT 0);",
    )?;
    Ok(db)
}

fn respond(mut s: TcpStream, items: &[(&str, &str)]) -> Result<()> {
    let mut events = vec![json!({"type":"response.created","response":{"id":"resp_local"}})];
    for (i, (phase, text)) in items.iter().enumerate() {
        events.push(json!({"type":"response.output_item.done","item":{"id":format!("msg_local_{i}"),
          "type":"message","role":"assistant","phase":phase,"content":[{"type":"output_text","text":text}]}}));
    }
    events.push(json!({"type":"response.completed","response":{"id":"resp_local","status":"completed","output":[]}}));
    let body: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
    write!(
        s,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}

fn transcript(path: &Path, complete: usize) -> Result<Vec<(String, String)>> {
    let read = || -> Result<Vec<Value>> {
        Ok(fs::read_to_string(path)?
            .lines()
            .map(serde_json::from_str)
            .collect::<serde_json::Result<_>>()?)
    };
    wait_until(|| {
        read().is_ok_and(|r| {
            r.iter()
                .filter(|v| v["payload"]["type"] == "task_complete")
                .count()
                >= complete
        })
    })
    .with_context(|| format!("awaiting {complete} completed turns"))?;
    let mut result = vec![];
    let mut skills = 0;
    for event in read()? {
        let p = &event["payload"];
        if event["type"] == "event_msg"
            && p["type"] == "item_completed"
            && p["item"]["type"] == "UserMessage"
            && p["item"]["content"][0]["type"] == "skill"
        {
            skills += 1;
        }
        if event["type"] == "response_item"
            && p["role"] == "assistant"
            && let Some(phase) = p["phase"].as_str()
        {
            result.push((
                phase.to_owned(),
                p["content"][0]["text"]
                    .as_str()
                    .context("no output")?
                    .to_owned(),
            ));
        }
    }
    assert_eq!(
        skills,
        complete - 2,
        "a routine event reached the desktop queue"
    );
    Ok(result)
}

#[test]
#[ignore = "requires installed Codex with app-server support and one open Mail process"]
fn desktop_routine_is_acknowledged_before_a_turn_and_mixed_mail_is_delivered_once() -> Result<()> {
    let (_tmp, h, cli, listener) = fixture()?;
    let db = index(&h)?;
    // The first two requests initialize the real active writer. The third
    // deliberately reproduces the old leak, entirely inside this fixture.
    let spy = listener.try_clone()?;
    let (served, calls) = mpsc::channel();
    let model = thread::spawn(move || -> Result<()> {
        for marker in ["LOCAL_SEED", "LOCAL_OWNER"] {
            let (s, _) = listener.accept()?;
            ensure!(request(&s)?.contains(marker));
            reply(s)?;
        }
        for rows in [
            &[
                ("commentary", "Checking fixture"),
                ("final_answer", "DONT_NOTIFY"),
            ][..],
            &[("final_answer", "Decision ready")][..],
        ] {
            let (s, _) = listener.accept()?;
            let prompt = request(&s)?;
            ensure!(prompt.contains("FIXTURE_SKILL_ONLY"));
            for private in [
                "Settings updated",
                "service@example.org",
                "Decision available",
            ] {
                ensure!(
                    !prompt.contains(private),
                    "mail metadata escaped into prompt"
                );
            }
            respond(s, rows)?;
            served.send(rows.len())?;
        }
        Ok(())
    });
    let tid = seed(&h, &cli)?;
    let socket = h.join(".codex/probe.sock");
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
        &tid,
        "--message",
        "LOCAL_OWNER",
        "--resume",
    ]))?;
    let sqlite = Connection::open_with_flags(
        h.join(".codex/state_5.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let rollout: String = sqlite.query_row(
        "SELECT rollout_path FROM threads WHERE id=?1",
        [&tid],
        |r| r.get(0),
    )?;
    let log = Path::new(&rollout);
    let initial = transcript(log, 2)?;
    let (service, anchor) = first(&h, &["watch", "--target", "wait", "signal", "test-anchor"])?;
    let until = (std::time::UNIX_EPOCH.elapsed()?.as_secs() + 90).to_string();
    let watch = run(
        &h,
        &[
            "watch",
            "--target",
            "codex",
            "--session",
            &tid,
            "--until",
            &until,
            "--after",
            "0",
            "mail-set",
            "--mailboxes",
            "1,2",
            "--domain",
            "example.org",
        ],
    )?;
    let id = watch["id"].as_str().context("missing Mail ID")?;
    let show = || run(&h, &["show", id]);
    let queued = |n: &str| run(&h, &["await", id, "--generation", n, "--timeout", "12"]);
    assert_eq!(watch["state"], "armed");
    db.execute_batch("INSERT INTO messages(message_id,subject) VALUES(101,1),(102,2)")?;
    assert_eq!(queued("1")?["state"], "queued");
    assert_eq!(calls.recv_timeout(Duration::from_secs(26))?, 2);
    let baseline = transcript(log, 3)?;
    assert_eq!(
        &baseline[initial.len()..],
        &[
            ("commentary".into(), "Checking fixture".into()),
            ("final_answer".into(), "DONT_NOTIFY".into())
        ]
    );
    let mut config = vec![
        "quiet",
        id,
        "--generation",
        "1",
        "--exact",
        "1",
        "--topic",
        "2",
    ];
    assert_eq!(run(&h, &config)?["preview"], true);
    assert!(show()?["cursor"]["quiet"].is_null());
    config.push("--apply");
    assert_eq!(run(&h, &config)?["rules"], 2);
    assert_eq!(run(&h, &config)?["applied"], false);
    let next = run(&h, &["rearm", id, "--generation", "1"])?;
    assert_eq!(next["generation"], 2);
    assert!(!support::command(&h, &config).output()?.status.success());
    // Two distinct routine items and one copy in another mailbox.
    db.execute_batch(
        "INSERT INTO messages(message_id,subject,mailbox) VALUES(103,1,1),(103,1,2),(104,3,1)",
    )?;
    wait_until(|| show().is_ok_and(|j| j["generation"] == 3))?;
    let silent = show()?;
    assert_eq!(silent["phase"], "armed");
    assert_eq!(silent["cursor"]["quiet"]["cycles"], 1);
    assert_eq!(silent["cursor"]["quiet"]["skipped"], 2);
    assert_eq!(silent["cursor"]["matches"], json!([]));
    assert_eq!(transcript(log, 3)?, baseline);
    assert!(
        !support::command(&h, &["stop", id, "--generation", "2"])
            .output()?
            .status
            .success()
    );
    drop(service);
    let _restarted = support::start(&h)?;
    // Late copy of a quiet item, a muted one, a real update and its copy.
    db.execute_batch("INSERT INTO messages(message_id,subject,mailbox) VALUES(104,3,2),(105,1,1),(106,4,1),(106,4,2)")?;
    assert_eq!(queued("3")?["state"], "queued");
    assert_eq!(calls.recv_timeout(Duration::from_secs(26))?, 1);
    model.join().expect("loopback responder")?;
    let delivered = show()?;
    assert_eq!(delivered["cursor"]["matches"], json!([8]));
    let quiet = &delivered["cursor"]["quiet"];
    assert_eq!(quiet["skipped"], 3);
    assert_eq!(quiet["cycles"], 1);
    assert_eq!(quiet["recent"][1]["forwarded"], 1);
    let clear = run(
        &h,
        &["quiet", id, "--generation", "3", "--clear", "--apply"],
    )?;
    assert_eq!(clear["rules"], 0);
    assert_eq!(show()?["cursor"]["quiet"]["skipped"], 3);
    assert!(!quiet.to_string().contains("example.org"));
    let end = transcript(log, 4)?;
    assert_eq!(&end[..baseline.len()], baseline.as_slice());
    assert_eq!(
        &end[baseline.len()..],
        &[("final_answer".into(), "Decision ready".into())]
    );
    run(&h, &["finish", id, "--generation", "3"])?;
    assert!(show().is_err());
    run(
        &h,
        &[
            "finish",
            anchor["id"].as_str().unwrap(),
            "--generation",
            "1",
        ],
    )?;
    spy.set_nonblocking(true)?;
    assert_eq!(
        spy.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    Ok(())
}
