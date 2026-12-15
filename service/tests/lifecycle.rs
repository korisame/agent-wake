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
