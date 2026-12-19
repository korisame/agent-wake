//! Exercise the real CLI and kqueue with no launchd, GUI app, network or live session.
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
mod support;
use support::{command, run, start};

#[test]
fn reboot_reports_a_lost_sign_in_reader_once_without_following_a_reused_pid() -> Result<()> {
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt};
    let d = tempfile::tempdir()?;
    let h = d.path();
    run(h, &["list"])?;
    let mut source: agent_wake::sources::Source = serde_json::from_value(json!({
        "kind":"web_badge", "pid":std::process::id(), "origin":"https://example.org",
        "path":"/inbox", "label":"Unread", "role":"toggle", "unique_window":true,
        "login_origin":"https://login.example.org"
    }))?;
    source.normalize()?;
    let id = uuid::Uuid::new_v4().to_string();
    let old = uuid::Uuid::new_v4().to_string();
    let watch = json!({
        "id":id, "session":"", "target":"wait", "cwd":h, "source":source,
        "cursor":{"position":1, "binding":old, "stamp":"old.window", "last":null,
            "badge":{"count":null, "available":false,"access":"waiting_for_inbox"}},
        "since":5, "until":null, "phase":"armed", "emitted":false,
        "generation":2, "worker":0, "changed":20, "attempts":0, "retry":0,
        "fault":null, "reader":null, "runtime":{"boot":old}
    });
    let file = h
        .join("Library/Application Support/Agent Wake/pending")
        .join(&id);
    fs::write(&file, serde_json::to_vec(&watch)?)?;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    let service = start(h)?;
    let receipt = command(
        h,
        &[
            "await",
            &id,
            "--generation",
            "2",
            "--timeout",
            "8",
            "--finish",
        ],
    )
    .output()?;
    assert!(!receipt.status.success());
    let receipt: Value = serde_json::from_slice(&receipt.stdout)?;
    assert_eq!(receipt["state"], "matched");
    assert_eq!(receipt["access"], "source_lost");
    assert_eq!(receipt["counter_available"], false);
    let dashboard = run(h, &["dashboard"])?;
    assert_eq!(dashboard["recent"][0]["access"], "source_lost");
    assert!(!dashboard.to_string().contains("example.org"));
    let state = run(h, &["show", &id])?;
    assert_eq!(state["runtime"]["restored"], 1);
    assert_eq!(state["cursor"]["binding"], old);
    assert!(state["cursor"]["badge"]["count"].is_null());
    assert!(run(h, &["rearm", &id, "--generation", "2"]).is_err());
    drop(service);
    let _next = start(h)?;
    assert_eq!(run(h, &["show", &id])?, state);
    assert!(
        command(h, &["finish", &id, "--generation", "2"])
            .output()?
            .status
            .success()
    );
    assert!(run(h, &["show", &id]).is_err());
    Ok(())
}

#[test]
fn only_one_consumer_can_finish_and_a_failed_ending_survives() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let (_svc, anchor) = support::first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    for ending in ["failed", "interrupted", "completed"] {
        let arm = run(
            h,
            &[
                "watch",
                "--target",
                "wait",
                "--stop-after",
                "1",
                "signal",
                "single",
            ],
        )?;
        let id = arm["id"].as_str().unwrap();
        let consume = || {
            command(
                h,
                &[
                    "await",
                    id,
                    "--generation",
                    "1",
                    "--finish",
                    "--timeout",
                    "5",
                ],
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        };
        let one = consume()?;
        let two = consume()?;
        run(h, &["emit", id, "--generation", "1", "--ending", ending])?;
        let replies = [one.wait_with_output()?, two.wait_with_output()?];
        let successful: Vec<_> = replies.iter().filter(|o| o.status.success()).collect();
        if ending == "completed" {
            assert_eq!(successful.len(), 1);
            let response: Value = serde_json::from_slice(&successful[0].stdout)?;
            assert_eq!(response["ending"], ending);
            assert_eq!(response["finished"], true);
            assert!(run(h, &["show", id]).is_err());
        } else {
            assert!(successful.is_empty());
            assert!(run(h, &["rearm", id, "--generation", "1"]).is_err());
            assert_eq!(run(h, &["show", id])?["cursor"]["ending"], ending);
            run(h, &["stop", id, "--generation", "1"])?;
        }
    }
    run(
        h,
        &["stop", anchor["id"].as_str().unwrap(), "--generation", "1"],
    )?;
    Ok(())
}

#[test]
fn shell_status_has_no_payload_and_cannot_replace_a_receipt() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let (_service, _anchor) =
        support::first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let watch = run(h, &["watch", "--target", "wait", "signal", "export"])?;
    let id = watch["id"].as_str().unwrap();
    for args in [
        &["emit", id, "--exit-code", "0"][..],
        &["emit", id, "--generation", "1", "--exit-code", "256"],
        &[
            "emit",
            id,
            "--generation",
            "1",
            "--exit-code",
            "0",
            "--ending",
            "failed",
        ],
        &[
            "emit",
            id,
            "--generation",
            "1",
            "--exit-code",
            "0",
            "--routine",
        ],
        &["emit", id, "--generation", "1", "--exit-code", "0; false"],
    ] {
        assert!(support::run(h, args).is_err());
    }
    let failed = ["emit", id, "--generation", "1", "--exit-code", "130"];
    assert_eq!(support::run(h, &failed)?["ending"], "failed");
    assert_eq!(support::run(h, &failed)?["ending"], "failed");
    assert!(support::run(h, &["emit", id, "--generation", "1", "--exit-code", "0"]).is_err());
    assert!(
        !support::run(h, &["show", id])?
            .to_string()
            .contains("exit_code")
    );
    support::run(h, &["rearm", id, "--generation", "1"])?;
    assert!(support::run(h, &failed).is_err());
    let done = ["emit", id, "--generation", "2", "--exit-code", "0"];
    assert_eq!(support::run(h, &done)?["ending"], "completed");
    support::run(
        h,
        &[
            "await",
            id,
            "--generation",
            "2",
            "--finish",
            "--timeout",
            "2",
        ],
    )?;
    Ok(())
}

#[test]
fn typed_signal_is_immutable_and_does_not_leak_into_the_next_generation() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let (_svc, anchor) = support::first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let watch = run(h, &["watch", "--target", "wait", "signal", "job"])?;
    let id = watch["id"].as_str().unwrap();
    assert!(
        run(
            h,
            &[
                "watch",
                "--target",
                "wait",
                "--per-message",
                "signal",
                "job"
            ]
        )
        .is_err()
    );
    assert!(run(h, &["emit", id, "--ending", "failed"]).is_err());
    assert!(
        run(
            h,
            &[
                "emit",
                id,
                "--generation",
                "1",
                "--ending",
                "untrusted-input"
            ]
        )
        .is_err()
    );
    let first = ["emit", id, "--generation", "1", "--ending", "failed"];
    run(h, &first)?;
    assert_eq!(
        run(h, &["await", id, "--generation", "1", "--timeout", "3"])?["ending"],
        "failed"
    );
    run(h, &first)?;
    assert!(
        run(
            h,
            &["emit", id, "--generation", "1", "--ending", "completed"]
        )
        .is_err()
    );
    assert!(run(h, &["rearm", id, "--per-message"]).is_err());
    assert!(run(h, &["rearm", id, "--per-message", "--generation", "1"]).is_err());
    let next = run(h, &["rearm", id, "--generation", "1"])?;
    assert_eq!(next["generation"], 2);
    assert!(next["ending"].is_null());
    assert!(run(h, &first).is_err());
    run(
        h,
        &["emit", id, "--generation", "2", "--ending", "completed"],
    )?;
    assert_eq!(
        run(h, &["await", id, "--generation", "2", "--timeout", "3"])?["ending"],
        "completed"
    );
    run(h, &["finish", id, "--generation", "2"])?;
    run(
        h,
        &[
            "cancel",
            anchor["id"].as_str().unwrap(),
            "--generation",
            "1",
        ],
    )?;
    Ok(())
}
#[test]
fn usage_crossing_survives_restart_and_rearms_after_recovery() -> Result<()> {
    use std::io::Write;
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let h = root.as_path();
    let sid = uuid::Uuid::new_v4().to_string();
    let dir = h.join(".codex/sessions/2000/01/01");
    std::fs::create_dir_all(&dir)?;
    let p = dir.join(format!("rollout-2000-01-01T12-00-00-{sid}.jsonl"));
    let mut f = std::fs::File::create_new(&p)?;
    let sample = |used: u8| serde_json::json!({"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"window_minutes":10080,"used_percent":used},"secondary":null}}});
    writeln!(f, "{}", sample(99))?;
    let db = rusqlite::Connection::open(h.join(".codex/state_5.sqlite"))?;
    db.execute_batch("CREATE TABLE threads(id TEXT,rollout_path TEXT,archived INTEGER)")?;
    db.execute(
        "INSERT INTO threads VALUES(?1,?2,0)",
        [sid.as_str(), p.to_str().unwrap()],
    )?;
    let base = h.join("Library/Application Support/Agent Wake/pending");
    let (daemon, anchor) = support::first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let args = ["watch", "--target", "wait", "codex-usage", "--thread", &sid];
    let watch = run(h, &args)?;
    let id = watch["id"].as_str().unwrap();
    assert_eq!(watch["state"], "armed");
    // The caller (including a temporary upgrade tree) can disappear while a
    // reader is active. Its durable working directory is independent of the
    // originating workspace recorded for delivery.
    let job = run(h, &["show", id])?;
    assert_eq!(job["cwd"], h.to_str().unwrap());
    let pid = job["reader"].as_u64().unwrap().to_string();
    let cwd = std::process::Command::new("/usr/sbin/lsof")
        .args(["-nP", "-a", "-dcwd", "-Fn", "-p", &pid])
        .output()?;
    ensure!(
        cwd.status.success(),
        "reader working directory not available"
    );
    let cwd = String::from_utf8(cwd.stdout)?;
    assert!(
        cwd.lines()
            .any(|line| line.strip_prefix('n').map(Path::new) == base.parent())
    );
    assert_eq!(run(h, &args)?["id"], id);
    assert!(run(h, &["emit", id]).is_err());
    drop(daemon);
    writeln!(f, "{}", sample(98))?;
    writeln!(f, "{}", sample(99))?;
    let _daemon = start(h)?;
    assert_eq!(
        run(h, &["await", id, "--timeout", "6"])?["state"],
        "matched"
    );
    let data = run(h, &["show", id])?;
    assert_eq!(data["cursor"]["matches"], serde_json::json!([10080]));
    writeln!(f, "{}", sample(100))?;
    assert_eq!(
        run(h, &["rearm", id, "--generation", "1"])?["state"],
        "armed"
    );
    writeln!(f, "{}", sample(2))?;
    writeln!(f, "{}", sample(100))?;
    assert_eq!(run(h, &["await", id, "--timeout", "6"])?["generation"], 2);
    run(h, &["finish", id, "--generation", "2"])?;
    run(h, &["cancel", anchor["id"].as_str().unwrap()])?;
    assert!(std::fs::read_dir(&base)?.next().is_none());
    Ok(())
}
#[test]
fn restart_rearm_duplicate_and_late_emit() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let watch = ["watch", "--target", "wait", "signal", "anchor"];
    let (service, original) = support::first(home, &watch)?;
    assert_eq!(original["state"], "armed");
    assert_eq!(run(home, &watch)?["id"], original["id"]);
    let id = original["id"].as_str().unwrap();
    let next = run(home, &["watch", "--target", "wait", "signal", "job"])?;
    let job = next["id"].as_str().unwrap();
    drop(service);
    let durable = run(home, &["emit", job, "--generation", "1"])?;
    assert_eq!(durable["state"], "matched");
    assert_eq!(
        run(home, &["await", job, "--generation", "1", "--timeout", "0"])?,
        durable
    );
    let _resumed = start(home)?;
    let matched = run(home, &["await", job, "--timeout", "4"])?;
    assert_eq!(matched["state"], "matched");
    assert_ne!(matched["worker"], original["worker"]);
    assert_eq!(
        run(home, &["rearm", job, "--generation", "1"])?["generation"],
        2
    );
    assert!(run(home, &["await", job, "--generation", "1", "--timeout", "1"]).is_err());
    for action in ["emit", "finish", "cancel", "rearm"] {
        assert!(run(home, &[action, job, "--generation", "1"]).is_err());
    }
    assert_eq!(run(home, &["show", job])?["phase"], "armed");
    run(home, &["emit", job, "--generation", "2"])?;
    run(home, &["await", job, "--generation", "2", "--timeout", "4"])?;
    run(home, &["finish", job, "--generation", "2"])?;
    assert!(run(home, &["show", job]).is_err());
    assert!(
        run(
            home,
            &[
                "watch", "--target", "wait", "--case", "../bad", "signal", "bad"
            ]
        )
        .is_err()
    );
    run(home, &["cancel", id])?;
    assert!(
        std::fs::read_dir(home.join("Library/Application Support/Agent Wake/pending"))?
            .next()
            .is_none()
    );
    Ok(())
}

#[test]
fn same_session_signal_burst_serializes_in_host() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    let proj = home.join("Documents/test");
    let bin = home.join(".local/bin/agy");
    let conv = home.join(".gemini/antigravity-cli/conversations");
    let sid = uuid::Uuid::new_v4().to_string();
    for dir in [&proj, &conv, bin.parent().unwrap()] {
        fs::create_dir_all(dir)?;
    }
    fs::write(conv.join(format!("{sid}.db")), b"")?;
    fs::write(
        &bin,
        r#"#!/bin/sh
set -eu
mkdir busy
trap 'rmdir busy' EXIT
sleep 0.06
echo "$2" >> calls
f="$4/event.json"
printf '{"session":"%s","id":"%s","generation":%s,"nonce":"%s","action":"SEEN"}\n' "$2" "$(plutil -extract id raw "$f")" "$(plutil -extract generation raw "$f")" "$(plutil -extract nonce raw "$f")" > "$4/ack.json"
printf '{"conversation_id":"%s","status":"SUCCESS","response":"OK"}\n' "$2"
"#,
    )?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;
    let mut arms = vec![];
    for i in 0..8 {
        arms.push(
            command(
                home,
                &[
                    "watch",
                    "--target",
                    "agy",
                    "--session",
                    &sid,
                    "signal",
                    &format!("job-{i}"),
                ],
            )
            .current_dir(&proj)
            .stdout(Stdio::piped())
            .spawn()?,
        );
    }
    let dir = home.join("Library/Application Support/Agent Wake/pending");
    let since = Instant::now();
    while !fs::read_dir(&dir).is_ok_and(|d| d.count() == 8) {
        ensure!(since.elapsed() < Duration::from_secs(8), "timeout");
        std::thread::sleep(Duration::from_millis(5));
    }
    let _svc = start(home)?;
    let mut ids = vec![];
    for child in arms {
        let out = child.wait_with_output()?;
        ensure!(out.status.success());
        let meta: Value = serde_json::from_slice(&out.stdout)?;
        assert!(meta["reader"].is_number());
        ids.push(meta["id"].as_str().unwrap().to_owned());
    }
    for id in &ids {
        run(home, &["emit", id])?;
    }
    for id in &ids {
        assert_eq!(
            run(home, &["await", id, "--timeout", "12"])?["state"],
            "resumed"
        );
        run(home, &["finish", id])?;
    }
    assert_eq!(fs::read_to_string(proj.join("calls"))?.lines().count(), 8);
    Ok(())
}

#[test]
fn routine_signals_are_generation_bound_and_never_consume_a_counted_wait() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let h = temp.path();
    let (_service, anchor) =
        support::first(h, &["watch", "--target", "wait", "signal", "ordinary"])?;
    let rejected =
        |args: &[&str]| -> Result<bool> { Ok(!command(h, args).output()?.status.success()) };
    let id = anchor["id"].as_str().unwrap();
    assert!(rejected(&["emit", id, "--generation", "1", "--routine"])?);
    assert_eq!(run(h, &["show", id])?["generation"], 1);
    let bin = h.join(".local/bin/agy");
    let conv = h.join(".gemini/antigravity-cli/conversations");
    let session = uuid::Uuid::new_v4().to_string();
    std::fs::create_dir_all(bin.parent().unwrap())?;
    std::fs::create_dir_all(&conv)?;
    std::fs::write(conv.join(format!("{session}.db")), b"")?;
    std::fs::write(bin, b"not an executable")?;
    let bounded = run(
        h,
        &[
            "watch",
            "--target",
            "agy",
            "--session",
            &session,
            "--stop-after",
            "1",
            "signal",
            "once",
        ],
    )?;
    let bound = bounded["id"].as_str().unwrap();
    assert!(rejected(&[
        "emit",
        bound,
        "--generation",
        "1",
        "--routine"
    ])?);
    run(h, &["stop", bound, "--generation", "1"])?;
    let direct = run(
        h,
        &[
            "watch",
            "--target",
            "agy",
            "--session",
            &session,
            "signal",
            "changes",
        ],
    )?;
    let recurring = direct["id"].as_str().unwrap();
    assert!(rejected(&["emit", recurring, "--routine"])?);
    assert!(rejected(&[
        "emit",
        recurring,
        "--generation",
        "1",
        "--routine",
        "--ending",
        "completed"
    ])?);
    let cycle = ["emit", recurring, "--generation", "1", "--routine"];
    let mut a = command(h, &cycle)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let b = command(h, &cycle).output()?;
    assert_ne!(a.wait()?.success(), b.status.success());
    let saved = run(h, &["show", recurring])?;
    assert_eq!(saved["phase"], "armed");
    assert_eq!(saved["generation"], 2);
    assert_eq!(saved["cursor"]["quiet"]["skipped"], 1);
    assert!(rejected(&["emit", recurring])?);
    assert!(rejected(&["finish", recurring])?);
    assert!(rejected(&["emit", recurring, "--generation", "1"])?);
    assert_eq!(
        run(h, &["emit", recurring, "--generation", "2", "--routine"])?["generation"],
        3
    );
    run(h, &["stop", recurring, "--generation", "3"])?;
    run(h, &["stop", id, "--generation", "1"])?;
    Ok(())
}

#[test]
fn old_boot_and_reused_pid_recover_file_and_pending_signal() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    let base = home.join("Library/Application Support/Agent Wake");
    let dir = base.join("pending");
    let project = home.join("Documents/QA");
    fs::create_dir_all(&project)?;
    run(&home, &["list"])?;
    let file = project.join("done");
    let parent = std::process::id();
    let mut ids = Vec::new();
    for kind in ["file", "signal", "legacy"] {
        let id = uuid::Uuid::new_v4().to_string();
        let mut job = serde_json::json!({"id":id,"session":"","target":"wait","cwd":project,
            "source":{"kind":"file","path":file},
            "since":0,"cursor":{"position":0,"binding":"","stamp":"absent","last":null},
            "until":null,"phase":"armed","emitted":false,"generation":7,"worker":parent,
            "changed":0,"attempts":0,"retry":0,"fault":null,"reader":parent,
            "runtime":{"boot":uuid::Uuid::new_v4().to_string(),"birth":123}});
        if kind == "signal" {
            job["source"] = serde_json::json!({"kind":"signal","name":"queued"});
            job["emitted"] = true.into();
            job["reader"] = Value::Null;
        }
        if kind == "legacy" {
            job.as_object_mut().unwrap().remove("runtime");
            job["source"]["path"] = serde_json::json!(project.join("legacy"));
        }
        let path = dir.join(&id);
        fs::write(&path, serde_json::to_vec(&job)?)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        ids.push(id);
    }
    fs::write(file, b"delivered while offline")?;
    fs::write(project.join("legacy"), b"1.1")?;
    let _svc = start(&home)?;
    for id in &ids {
        let v = run(&home, &["await", id, "--timeout", "6"])?;
        assert_eq!(v["state"], "matched");
        let j = run(&home, &["show", id])?;
        assert_eq!(j["generation"], 7);
        assert_eq!(j["runtime"]["restored"], 1);
        assert_ne!(j["reader"], parent);
        assert_eq!(
            j["runtime"]["boot"],
            serde_json::from_slice::<Value>(&fs::read(base.join("listener.json"))?)?["boot"]
        );
        run(&home, &["finish", id, "--generation", "7"])?;
    }
    Ok(())
}
#[test]
fn interrupted_dispatch_is_not_sent_a_second_time() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    run(&home, &["list"])?;
    let id = uuid::Uuid::new_v4().to_string();
    let pending = home
        .join("Library/Application Support/Agent Wake/pending")
        .join(&id);
    let watch = serde_json::json!({"id":id,"session":uuid::Uuid::new_v4().to_string(),"target":"agy","cwd":home,
        "source":{"kind":"signal","name":"interrupted"},"since":0,
        "cursor":{"position":8,"binding":"","stamp":"","last":null,"matches":[8]},
        "until":null,"phase":"dispatching","emitted":true,"generation":1,"worker":1,
        "changed":0,"attempts":0,"retry":0,"fault":null,"reader":std::process::id()});
    fs::write(&pending, serde_json::to_vec(&watch)?)?;
    fs::set_permissions(pending, fs::Permissions::from_mode(0o600))?;
    assert!(
        !command(&home, &["prepare-upgrade"])
            .output()?
            .status
            .success()
    );
    let _svc = start(&home)?;
    let output = command(&home, &["await", &id, "--timeout", "5"]).output()?;
    assert!(!output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout)?["state"],
        "uncertain"
    );
    let state = run(&home, &["show", &id])?;
    assert_eq!(state["cursor"]["matches"], serde_json::json!([8]));
    assert_eq!(state["generation"], 1);
    Ok(())
}

// The entire context can go missing between registration and dispatch. A
// preflight failure must preserve the matched generation, including file hits.
#[test]
fn unavailable_session_keeps_match_until_specific_recovery() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    let proj = home.join("session");
    let bin = home.join(".local/bin/agy");
    let conv = home.join(".gemini/antigravity-cli/conversations");
    let sid = uuid::Uuid::new_v4().to_string();
    for dir in [&proj, &conv, bin.parent().unwrap()] {
        fs::create_dir_all(dir)?;
    }
    fs::write(conv.join(format!("{sid}.db")), b"")?;
    fs::write(
        &bin,
        r#"#!/bin/sh
set -eu
f="$4/event.json"
test "$3" = --add-dir
test "$5" = --print
test "${11}" = --sandbox
test "${12}" = --disable-slash-commands
test "${13}" = --settings
test "${14}" = '{"useG1Credits":false}'
test "${15}" = --model
test "${16}" = test-model
test "$6" = "Agent Wake"
test "$(stat -f %Lp "$4")" = 700
test "$(stat -f %Lp "$f")" = 600
printf '%s\n' "$4" >> calls
gen=$(plutil -extract generation raw "$f")
if [ "$gen" = 1 ];then act=REARM;else act=FINISH;fi
printf '{"session":"%s","id":"%s","generation":%s,"nonce":"%s","action":"%s"}\n' "$2" "$(plutil -extract id raw "$f")" "$gen" "$(plutil -extract nonce raw "$f")" "$act" > "$4/ack.json"
printf '{"conversation_id":"%s","status":"SUCCESS","response":"OK"}\n' "$2"
"#,
    )?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;
    let result_file = home.join("output");
    // Install the subscription before the producer can publish. Give a
    // loaded runner time to spawn the mock client without executing repeated
    // CLI probes that compete with the service for the same state lock.
    let pending = home.join("Library/Application Support/Agent Wake/pending");
    run(&home, &["list"])?;
    let mut changes = agent_wake::events::Events::new()?;
    changes.watch(&pending)?;
    let mut reg = command(
        &home,
        &[
            "watch",
            "--target",
            "agy",
            "--session",
            &sid,
            "--agy-model",
            "test-model",
            "file",
            result_file.to_str().unwrap(),
        ],
    )
    .current_dir(&proj)
    .stdout(Stdio::piped())
    .spawn()?;
    if !changes.wait(Duration::from_secs(8))? {
        let _ = reg.kill();
        let _ = reg.wait();
        anyhow::bail!("missing initial registration");
    }
    let _svc = start(&home)?;
    let arm = reg.wait_with_output()?;
    ensure!(arm.status.success());
    let info: Value = serde_json::from_slice(&arm.stdout)?;
    let id = info["id"].as_str().unwrap();
    assert!(info["reader"].is_number());
    fs::rename(&proj, home.join("offline"))?;
    // Publish one event. Opening the destination and then writing can
    // expose two legitimate changes (an empty file, then the payload).
    let staging = home.join("output.tmp");
    fs::write(&staging, b"first")?;
    fs::rename(&staging, &result_file)?;
    let await_result = command(&home, &["await", id, "--timeout", "5"]).output()?;
    assert!(!await_result.status.success());
    let blocked = run(&home, &["show", id])?;
    assert_eq!(blocked["phase"], "needs_host");
    assert_eq!(blocked["generation"], 1);
    assert_eq!(blocked["emitted"], true);
    assert_eq!(
        blocked["cursor"]["stamp"]
            .as_str()
            .unwrap()
            .split(':')
            .nth(2),
        Some("5"),
        "must have observed the whole first event: {}",
        blocked["cursor"]["stamp"]
    );
    assert!(!home.join("offline/calls").exists());
    let other = uuid::Uuid::new_v4().to_string();
    assert!(
        command(&home, &["recover", &other])
            .output()?
            .status
            .success()
    );
    assert_eq!(run(&home, &["show", id])?, blocked);
    fs::rename(home.join("offline"), &proj)?;
    assert!(command(&home, &["recover", id]).output()?.status.success());
    let bound = Duration::from_secs(20);
    let start = Instant::now();
    loop {
        let s = run(&home, &["show", id])?;
        if s["phase"] == "armed" && s["generation"] == 2 {
            assert_eq!(s["cursor"]["stamp"], blocked["cursor"]["stamp"]);
            assert_eq!(s["emitted"], false);
            break;
        }
        ensure!(
            s["phase"] != "uncertain"
                && s["phase"] != "failed"
                && start.elapsed() < bound
                && changes.wait(bound.saturating_sub(start.elapsed()))?,
            "missing rearm: phase={} generation={} fault={} started={}",
            s["phase"],
            s["generation"],
            s["fault"],
            proj.join("calls").exists()
        );
    }
    fs::write(&staging, b"second event")?;
    fs::rename(&staging, &result_file)?;
    let start = Instant::now();
    while pending.join(id).exists() {
        ensure!(
            start.elapsed() < bound && changes.wait(bound.saturating_sub(start.elapsed()))?,
            "missing finish"
        );
    }
    assert!(run(&home, &["show", id]).is_err());
    let paths = fs::read_to_string(proj.join("calls"))?;
    assert_eq!(paths.lines().count(), 2);
    for f in paths.lines() {
        assert!(!Path::new(f).exists());
    }
    Ok(())
}

#[test]
fn host_events_exits_cleanly_on_sigterm_and_sigint() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};

    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    run(&home, &["list"])?;
    let root = home.join("Library/Application Support/Agent Wake");
    let pending = root.join("pending");
    let target_file = home.join("watched-pending.txt");
    let boot = agent_wake::process::boot()?;
    let lock_path = root.join("state.lock");

    for sig in [libc::SIGTERM, libc::SIGINT] {
        let id = uuid::Uuid::new_v4().to_string();
        let lock = fs::File::options()
            .create(true)
            .append(true)
            .open(&lock_path)?;
        lock.lock()?;
        let mut child = command(&home, &["host-events", &id]).spawn()?;
        let pid = child.id();
        let birth = agent_wake::process::birth(pid)?;
        let watch = serde_json::json!({
            "id": id,
            "session": "",
            "target": "wait",
            "cwd": home,
            "source": {"kind": "file", "path": target_file},
            "cursor": {"position": 0, "binding": "", "stamp": "absent", "last": null},
            "since": 0,
            "until": null,
            "phase": "starting",
            "emitted": false,
            "generation": 1,
            "worker": 0,
            "changed": 1,
            "attempts": 0,
            "retry": 0,
            "fault": null,
            "reader": pid,
            "runtime": {"boot": boot, "birth": birth}
        });
        let path = pending.join(&id);
        fs::write(&path, serde_json::to_vec(&watch)?)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        lock.unlock()?;
        drop(lock);

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let state = run(&home, &["show", &id])?;
            if state["phase"] == "armed" {
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "host-events never armed: {state}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // Confirm host-events is parked idle in ev.wait before signalling it.
        std::thread::sleep(Duration::from_millis(150));
        assert!(
            child.try_wait()?.is_none(),
            "host-events exited unexpectedly while idle"
        );

        let stopped = Instant::now();
        // SAFETY: positive PID of our own unreaped child.
        assert_eq!(unsafe { libc::kill(pid as i32, sig) }, 0);
        let status = child.wait()?;
        assert_eq!(
            status.code(),
            Some(0),
            "host-events must exit cleanly on signal {sig}, got {status:?}"
        );
        assert!(
            stopped.elapsed() < Duration::from_secs(3),
            "host-events took too long to stop on signal {sig}: {:?}",
            stopped.elapsed()
        );
        let after = run(&home, &["show", &id])?;
        assert_eq!(after["phase"], "armed");
        assert_eq!(after["emitted"], false);
        assert!(after["fault"].is_null());
        fs::remove_file(&path)?;
    }
    Ok(())
}

#[test]
fn host_events_defers_pre_submission_codex_delivery_on_sigterm() -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::PermissionsExt};

    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    run(&home, &["list"])?;
    let root = home.join("Library/Application Support/Agent Wake");
    let pending = root.join("pending");
    let docs = home.join("Documents");
    fs::create_dir_all(&docs)?;

    let bin = home.join(".local/bin/codex");
    fs::create_dir_all(bin.parent().unwrap())?;
    fs::write(&bin, "#!/bin/sh\nexit 1\n")?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;

    let session = uuid::Uuid::new_v4().to_string();
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir)?;
    let db = rusqlite::Connection::open(codex_dir.join("state_5.sqlite"))?;
    db.execute_batch("CREATE TABLE threads(id TEXT, archived INTEGER);")?;
    db.execute("INSERT INTO threads VALUES(?1, 0)", [&session])?;
    drop(db);

    // Hold the original-thread writer gate externally so host-events parks
    // pre-submission inside deliver() -> codex::send()'s retry wait loop.
    let digest = hex::encode(Sha256::digest(session.as_bytes()));
    let writer_lock = fs::File::options()
        .create(true)
        .append(true)
        .open(root.join(format!("codex-writer-{digest}.lock")))?;
    writer_lock.try_lock()?;

    let id = uuid::Uuid::new_v4().to_string();
    let boot = agent_wake::process::boot()?;
    let state_lock = fs::File::options()
        .create(true)
        .append(true)
        .open(root.join("state.lock"))?;
    state_lock.lock()?;
    let mut child = command(&home, &["host-events", &id]).spawn()?;
    let pid = child.id();
    let birth = agent_wake::process::birth(pid)?;
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;
    let watch = serde_json::json!({
        "id": id,
        "session": session,
        "target": "codex",
        "codex_idle_only": true,
        "cwd": docs,
        "source": {"kind": "signal", "name": "host-events-sigterm-defer"},
        "cursor": {"position": 0, "binding": "", "stamp": "", "last": null},
        "since": 0,
        "until": now_secs + 300,
        "phase": "dispatching",
        "emitted": true,
        "generation": 1,
        "worker": 1,
        "changed": now_secs,
        "attempts": 0,
        "retry": 0,
        "fault": null,
        "reader": pid,
        "runtime": {"boot": boot, "birth": birth}
    });
    let path = pending.join(&id);
    fs::write(&path, serde_json::to_vec(&watch)?)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    state_lock.unlock()?;
    drop(state_lock);

    // Confirm host-events stays alive and parked inside codex::send().
    std::thread::sleep(Duration::from_millis(450));
    assert!(
        child.try_wait()?.is_none(),
        "host-events exited unexpectedly before SIGTERM"
    );
    assert_eq!(run(&home, &["show", &id])?["phase"], "dispatching");

    let stopped = Instant::now();
    // SAFETY: positive PID of our own unreaped child.
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGTERM) }, 0);
    let status = child.wait()?;
    assert_eq!(
        status.code(),
        Some(0),
        "host-events must defer and exit cleanly on SIGTERM, got {status:?}"
    );
    assert!(
        stopped.elapsed() < Duration::from_secs(3),
        "SIGTERM hung on parked host-events delivery ({:?})",
        stopped.elapsed()
    );
    let deferred = run(&home, &["show", &id])?;
    assert_eq!(deferred["phase"], "armed");
    assert_eq!(deferred["emitted"], true);

    // A subsequent listener must NOT mark the deferred watch Uncertain; it
    // recovers a fresh host-events reader and re-enters dispatching.
    let _svc = start(&home)?;
    let deadline = Instant::now() + Duration::from_secs(6);
    let new_reader = loop {
        let state = run(&home, &["show", &id])?;
        assert_ne!(
            state["phase"], "uncertain",
            "listener marked deferred host-events watch uncertain: {state}"
        );
        if state["phase"] == "dispatching"
            && let Some(reader) = state["reader"].as_u64()
            && reader != u64::from(pid)
        {
            break reader as u32;
        }
        ensure!(
            Instant::now() < deadline,
            "listener did not resume deferred watch: {state}"
        );
        std::thread::sleep(Duration::from_millis(30));
    };

    // Cancel cleanly and verify the replacement host-events reader exits too.
    run(&home, &["cancel", &id, "--generation", "1"])?;
    let exit_deadline = Instant::now() + Duration::from_secs(5);
    while agent_wake::process::birth(new_reader).is_ok() {
        ensure!(
            Instant::now() < exit_deadline,
            "replacement host-events reader {new_reader} did not exit after cancel"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    writer_lock.unlock()?;
    drop(writer_lock);
    Ok(())
}

#[test]
fn listener_adopts_worker_for_newly_needs_host_watch() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};

    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let (_svc, anchor) = support::first(&home, &["watch", "--target", "wait", "signal", "anchor"])?;
    let listener_pid = anchor["worker"].as_u64().unwrap();
    let root = home.join("Library/Application Support/Agent Wake");
    let id = uuid::Uuid::new_v4().to_string();
    let boot = agent_wake::process::boot()?;
    let original_changed = 1_700_000_000i64;
    let blocked = serde_json::json!({
        "id": id,
        "session": "",
        "target": "wait",
        "cwd": home,
        "source": {"kind": "signal", "name": "blocked-needs-host"},
        "cursor": {"position": 7, "binding": "", "stamp": "", "last": null},
        "since": 0,
        "until": null,
        "phase": "needs_host",
        "emitted": false,
        "generation": 2,
        "worker": 0,
        "changed": original_changed,
        "attempts": 0,
        "retry": 0,
        "fault": "client closed",
        "reader": null,
        "runtime": {"boot": boot}
    });
    let state_lock = fs::File::options()
        .create(true)
        .append(true)
        .open(root.join("state.lock"))?;
    state_lock.lock()?;
    let path = root.join("pending").join(&id);
    fs::write(&path, serde_json::to_vec(&blocked)?)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    state_lock.unlock()?;
    drop(state_lock);

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = run(&home, &["show", &id])?;
        if state["worker"] == listener_pid {
            assert_eq!(state["phase"], "needs_host");
            assert_eq!(state["changed"], original_changed);
            assert_eq!(state["fault"], "client closed");
            assert_eq!(state["generation"], 2);
            assert_eq!(state["cursor"]["position"], 7);
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "listener did not adopt needs_host worker: {state}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    run(&home, &["cancel", &id, "--generation", "2"])?;
    run(
        &home,
        &[
            "cancel",
            anchor["id"].as_str().unwrap(),
            "--generation",
            "1",
        ],
    )?;
    Ok(())
}

#[test]
fn host_events_sigterm_while_listener_running_defers_and_respawns_without_uncertain() -> Result<()>
{
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::PermissionsExt};

    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let (_svc, anchor) = support::first(&home, &["watch", "--target", "wait", "signal", "anchor"])?;
    let root = home.join("Library/Application Support/Agent Wake");
    let docs = home.join("Documents");
    fs::create_dir_all(&docs)?;

    let bin = home.join(".local/bin/codex");
    fs::create_dir_all(bin.parent().unwrap())?;
    fs::write(&bin, "#!/bin/sh\nexit 1\n")?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;

    let session = uuid::Uuid::new_v4().to_string();
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir)?;
    let db = rusqlite::Connection::open(codex_dir.join("state_5.sqlite"))?;
    db.execute_batch("CREATE TABLE threads(id TEXT, archived INTEGER);")?;
    db.execute("INSERT INTO threads VALUES(?1, 0)", [&session])?;
    drop(db);

    let digest = hex::encode(Sha256::digest(session.as_bytes()));
    let writer_lock = fs::File::options()
        .create(true)
        .append(true)
        .open(root.join(format!("codex-writer-{digest}.lock")))?;
    writer_lock.try_lock()?;

    // Register a protected-folder Codex idle-only watch while listener::serve is live.
    let out = command(
        &home,
        &[
            "watch",
            "--target",
            "codex",
            "--session",
            &session,
            "--codex-idle-only",
            "signal",
            "live-sigterm",
        ],
    )
    .current_dir(&docs)
    .output()?;
    ensure!(out.status.success(), "watch registration failed: {out:?}");
    let created: Value = serde_json::from_slice(&out.stdout)?;
    let id = created["id"].as_str().unwrap().to_owned();
    let initial_reader = created["reader"].as_u64().unwrap() as u32;

    // 1. SIGTERM on idle host-events while listener is live must cleanly respawn.
    // SAFETY: positive PID of our own test host-events reader.
    assert_eq!(
        unsafe { libc::kill(initial_reader as i32, libc::SIGTERM) },
        0
    );
    let deadline = Instant::now() + Duration::from_secs(6);
    let armed_reader = loop {
        let state = run(&home, &["show", &id])?;
        assert_ne!(state["phase"], "needs_host");
        assert_ne!(state["phase"], "uncertain");
        if state["phase"] == "armed"
            && let Some(r) = state["reader"].as_u64()
            && r != u64::from(initial_reader)
        {
            break r as u32;
        }
        ensure!(
            Instant::now() < deadline,
            "listener did not respawn idle host-events reader: {state}"
        );
        std::thread::sleep(Duration::from_millis(25));
    };

    // 2. Emit so host-events parks pre-submission inside deliver() -> codex::send(),
    // then SIGTERM host-events WHILE listener::serve IS STILL RUNNING.
    run(&home, &["emit", &id, "--generation", "1"])?;
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let state = run(&home, &["show", &id])?;
        if state["phase"] == "dispatching" && state["reader"] == u64::from(armed_reader) {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "watch did not enter dispatching: {state}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    std::thread::sleep(Duration::from_millis(250));

    // SAFETY: positive PID of our own test host-events reader.
    assert_eq!(unsafe { libc::kill(armed_reader as i32, libc::SIGTERM) }, 0);
    let deadline = Instant::now() + Duration::from_secs(6);
    let replacement = loop {
        let state = run(&home, &["show", &id])?;
        assert_ne!(
            state["phase"], "uncertain",
            "live listener marked SIGTERM-deferred host-events watch uncertain: {state}"
        );
        if state["phase"] == "dispatching"
            && let Some(r) = state["reader"].as_u64()
            && r != u64::from(armed_reader)
        {
            break r as u32;
        }
        ensure!(
            Instant::now() < deadline,
            "live listener did not respawn deferred dispatching reader: {state}"
        );
        std::thread::sleep(Duration::from_millis(25));
    };

    // Verify the old reader exited cleanly and cancel the watch + anchor.
    let exit_deadline = Instant::now() + Duration::from_secs(5);
    while agent_wake::process::birth(armed_reader).is_ok() {
        ensure!(Instant::now() < exit_deadline, "old reader did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
    run(&home, &["cancel", &id, "--generation", "1"])?;
    let exit_deadline = Instant::now() + Duration::from_secs(5);
    while agent_wake::process::birth(replacement).is_ok() {
        ensure!(
            Instant::now() < exit_deadline,
            "replacement reader did not exit after cancel"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    run(
        &home,
        &[
            "cancel",
            anchor["id"].as_str().unwrap(),
            "--generation",
            "1",
        ],
    )?;
    writer_lock.unlock()?;
    drop(writer_lock);
    Ok(())
}
