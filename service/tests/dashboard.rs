//! Black-box tests of the native dashboard's small, source-free wire format.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::Path,
};
use support::{command, first, run};
mod support;

const ROOT: &str = "Library/Application Support/Agent Wake";
fn write_private(file: &Path, value: &Value) -> Result<()> {
    fs::write(file, serde_json::to_vec(value)?)?;
    fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
    Ok(())
}
fn view(h: &Path) -> Result<Value> {
    run(h, &["dashboard"])
}
fn manage(h: &Path, choice: &str) -> Result<()> {
    ensure!(run(h, &["dashboard", "--history", choice])?["updated"] == true);
    Ok(())
}

#[test]
fn stop_from_a_stale_dashboard_cannot_consume_a_result_or_a_later_generation() -> Result<()> {
    let t = tempfile::tempdir()?;
    let h = t.path();
    let (_service, _anchor) = first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    manage(h, "enable")?;
    let arm = run(h, &["watch", "--target", "wait", "signal", "private-stop"])?;
    let id = arm["id"].as_str().unwrap();
    let stop = ["stop", id, "--generation", "1", "--pending-only"];
    run(
        h,
        &["emit", id, "--generation", "1", "--ending", "completed"],
    )?;
    ensure!(run(h, &stop).is_err());
    ensure!(run(h, &["await", id, "--generation", "1", "--timeout", "0"])?["state"] == "matched");
    let current = view(h)?;
    ensure!(current["recent"][0]["can_stop"] == false);
    run(h, &["rearm", id, "--generation", "1"])?;
    ensure!(run(h, &stop).is_err());
    let still_live = run(h, &["show", id])?;
    ensure!(still_live["phase"] == "armed" && still_live["generation"] == 2);
    let second = ["stop", id, "--generation", "2", "--pending-only"];
    ensure!(run(h, &second)?["state"] == "stopped");
    ensure!(run(h, &second)?["state"] == "absent");
    let state = view(h)?;
    ensure!(state["active"].as_array().unwrap().len() == 1);
    ensure!(state["recent"].as_array().unwrap().len() == 2);
    ensure!(state["recent"][0]["action"] == "stopped");
    Ok(())
}

#[test]
fn a_claimed_dispatch_cannot_be_stopped_from_an_open_confirmation() -> Result<()> {
    let t = tempfile::tempdir()?;
    let h = t.path();
    run(h, &["list"])?;
    let id = uuid::Uuid::new_v4().to_string();
    let path = h.join(ROOT).join("pending").join(&id);
    for (phase, emitted) in [
        ("armed", true),
        ("dispatching", true),
        ("dispatching", false),
    ] {
        let record = json!({"id":id,"target":"codex","session":uuid::Uuid::new_v4().to_string(),"cwd":h,
            "source":{"kind":"signal","name":"test"},"cursor":{"position":0,"binding":"","stamp":""},
            "since":1,"changed":2,"generation":1,"phase":phase,"emitted":emitted,"worker":0,"attempts":0,"retry":0});
        write_private(&path, &record)?;
        let before = fs::read(&path)?;
        ensure!(view(h)?["active"][0]["can_stop"] == false);
        ensure!(run(h, &["stop", &id, "--generation", "1", "--pending-only"]).is_err());
        ensure!(fs::read(&path)? == before);
    }
    Ok(())
}
#[test]
fn existing_records_are_visible_but_confidential_fields_are_not() -> Result<()> {
    let t = tempfile::tempdir()?;
    let home = t.path();
    run(home, &["list"])?;
    let root = home.join(ROOT);
    let id = uuid::Uuid::new_v4().to_string();
    let file = root.join("pending").join(&id);
    let session = uuid::Uuid::new_v4().to_string();
    let mut job = json!({"id":id, "session":session,"target":"codex","cwd":home,
        "source":{"kind":"beeper","account":"private-acct","chat":"private-chat","sender":"private-person"},
        "cursor":{"position":30,"binding":"private-binding","stamp":"private-stamp","last":null},
        "case":"private-case","since":5,"until":null,"phase":"needs_host","emitted":false,
        "generation":8,"worker":1,"changed":20,"attempts":1,"retry":0,"fault":"private-error","reader":null});
    write_private(&file, &job)?;
    let original = fs::read(&file)?;
    let visible = view(home)?;
    assert_eq!(visible["schema"], 1);
    assert_eq!(visible["history"], "off");
    assert_eq!(visible["active"][0]["issue"], "host");
    assert_eq!(visible["active"][0]["source"], "beeper");
    assert_eq!(visible["active"][0]["generation"], 8);
    for secret in [&session[..], "private-", home.to_str().unwrap()] {
        assert!(!visible.to_string().contains(secret));
    }
    let named = run(home, &["dashboard", "--names"])?;
    assert_eq!(named["active"][0]["name"], "private-case");
    assert!(!named.to_string().contains("private-person"));
    assert_eq!(fs::read(&file)?, original);
    // A result wins over the prior pending copy after a power interruption.
    job["phase"] = json!("failed");
    let finished = root.join("results").join(&id);
    write_private(&finished, &job)?;
    let after = view(home)?;
    assert_eq!(after["active"], json!([]));
    assert_eq!(after["recent"][0]["phase"], "failed");
    assert!(file.exists() && finished.exists());
    manage(home, "init")?;
    run(home, &["finish", &id, "--generation", "8"])?;
    let bytes = fs::read_to_string(root.join("dashboard-history.json"))?;
    assert!(
        !bytes.contains("private-")
            && !bytes.contains(&session)
            && !bytes.contains(home.to_str().unwrap())
    );
    assert!(
        run(home, &["dashboard", "--names"])?["recent"][0]
            .get("name")
            .is_none()
    );
    Ok(())
}
#[test]
fn archive_follows_committed_generations_and_never_consumes_a_result() -> Result<()> {
    let t = tempfile::tempdir()?;
    let h = t.path();
    let (_svc, anchor) = first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let other = anchor["id"].as_str().unwrap();
    let obsolete = run(h, &["watch", "--target", "wait", "signal", "old"])?;
    run(h, &["cancel", obsolete["id"].as_str().unwrap()])?;
    assert!(!h.join(ROOT).join("dashboard-history.json").exists());
    manage(h, "enable")?;
    let a = run(h, &["watch", "--target", "wait", "signal", "private-token"])?;
    let id = a["id"].as_str().unwrap();
    assert!(view(h)?["listener"] == true);
    run(h, &["emit", id, "--generation", "1", "--ending", "failed"])?;
    let data = view(h)?;
    assert_eq!(data["active"].as_array().unwrap().len(), 1);
    assert_eq!(data["recent"][0]["ending"], "failed");
    assert!(data["recent"][0]["action"].is_null());
    run(h, &["rearm", id, "--generation", "1"])?;
    assert!(
        !command(h, &["stop", id, "--generation", "1"])
            .output()?
            .status
            .success()
    );
    let data = view(h)?;
    assert_eq!(data["active"].as_array().unwrap().len(), 2);
    assert_eq!(data["recent"][0]["action"], "rearmed");
    assert_eq!(data["recent"][0]["generation"], 1);
    assert_eq!(data["recent"][0]["ending"], "failed");
    assert_eq!(
        run(h, &["stop", id, "--generation", "2"])?["state"],
        "stopped"
    );
    assert_eq!(
        run(h, &["stop", id, "--generation", "2"])?["state"],
        "absent"
    );
    let data = view(h)?;
    assert_eq!(data["recent"].as_array().unwrap().len(), 2);
    assert_eq!(data["recent"][0]["action"], "stopped");
    assert_eq!(data["recent"][0]["generation"], 2);
    let dir = h.join(ROOT);
    assert_eq!(
        fs::metadata(dir.join("dashboard-history.json"))?.mode() & 0o077,
        0
    );
    assert!(!data.to_string().contains("private-token"));
    manage(h, "pause")?;
    manage(h, "init")?;
    assert_eq!(view(h)?["history"], "paused");
    run(h, &["emit", other])?;
    manage(h, "clear")?;
    assert_eq!(view(h)?["recent"][0]["id"], other);
    run(h, &["finish", other])?;
    assert_eq!(view(h)?["recent"], json!([]));
    Ok(())
}
#[test]
fn consuming_and_bounded_waits_are_recorded_once() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    manage(h, "init")?;
    let (_svc, _anchor) = first(h, &["watch", "--target", "wait", "signal", "other"])?;
    for method in ["await", "rearm"] {
        let j = run(
            h,
            &[
                "watch",
                "--target",
                "wait",
                "--stop-after",
                "1",
                "signal",
                method,
            ],
        )?;
        let id = j["id"].as_str().unwrap();
        run(
            h,
            &["emit", id, "--generation", "1", "--ending", "completed"],
        )?;
        if method == "await" {
            run(
                h,
                &[
                    "await",
                    id,
                    "--generation",
                    "1",
                    "--finish",
                    "--timeout",
                    "1",
                ],
            )?;
        } else {
            run(h, &["rearm", id, "--generation", "1"])?;
        }
    }
    let rows = view(h)?["recent"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter().all(|r| r["action"] == "finished"
            && r["ending"] == "completed"
            && r["stop_after"] == 1)
    );
    Ok(())
}
#[test]
fn corrupt_or_linked_archive_cannot_block_stop_or_redirect_writes() -> Result<()> {
    let t = tempfile::tempdir()?;
    let h = t.path();
    let (_svc, anchor) = first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let file = h.join(ROOT).join("dashboard-history.json");
    let unrelated = h.join("unrelated");
    fs::write(&unrelated, "intact")?;
    symlink(&unrelated, &file)?;
    assert_eq!(view(h)?["history"], "unavailable");
    assert!(
        !command(h, &["dashboard", "--history", "clear"])
            .output()?
            .status
            .success()
    );
    run(
        h,
        &["stop", anchor["id"].as_str().unwrap(), "--generation", "1"],
    )?;
    assert_eq!(fs::read_to_string(unrelated)?, "intact");
    assert!(file.is_symlink());
    fs::remove_file(&file)?;
    let future = json!({"schema":2,"enabled":true,"entries":[]});
    write_private(&file, &future)?;
    assert_eq!(view(h)?["history"], "unavailable");
    assert!(
        !command(h, &["dashboard", "--history", "enable"])
            .output()?
            .status
            .success()
    );
    assert_eq!(fs::read(file)?, serde_json::to_vec(&future)?);
    Ok(())
}

#[test]
fn history_is_bounded_and_deduplicated_by_generation() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    manage(h, "init")?;
    let id = uuid::Uuid::new_v4().to_string();
    let dir = h.join(ROOT);
    let file = dir.join("results").join(&id);
    let archive = dir.join("dashboard-history.json");
    let mut job = json!({"id":id, "session":"","target":"wait","cwd":h,
        "source":{"kind":"signal","name":"private"},
        "cursor":{"position":0,"binding":"","stamp":"","last":null},
        "since":15,"until":null,"phase":"matched","emitted":true,
        "generation":1,"worker":1,"changed":20,"attempts":1,"retry":0,"fault":null,"reader":null});
    write_private(&file, &job)?;
    run(h, &["finish", &id])?;
    let mut saved: Value = serde_json::from_slice(&fs::read(&archive)?)?;
    let mut first = saved["entries"][0].clone();
    saved["entries"] = Value::Array(
        (1..=100)
            .rev()
            .map(|g| {
                first["generation"] = json!(g);
                first.clone()
            })
            .collect(),
    );
    write_private(&archive, &saved)?;
    for _ in 0..2 {
        job["generation"] = json!(101);
        write_private(&file, &job)?;
        let before = view(h)?;
        ensure!(before["recent"].as_array().unwrap().len() <= 101);
        run(h, &["finish", &id, "--generation", "101"])?;
    }
    let after = view(h)?;
    assert_eq!(after["capacity"], 100);
    let rows = after["recent"].as_array().unwrap();
    assert_eq!(rows.len(), 100);
    assert_eq!(rows[0]["generation"], 101);
    assert_eq!(rows[99]["generation"], 2);
    ensure!(fs::metadata(archive)?.len() < 65536);
    Ok(())
}

#[test]
fn check_in_is_explicit_one_shot_and_never_an_outcome() -> Result<()> {
    let t = tempfile::tempdir()?;
    let h = t.path();
    let (_service, anchor) = first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let other = anchor["id"].as_str().unwrap();
    manage(h, "enable")?;
    let args = ["watch", "--target", "wait", "check-in", "private-step"];
    let job = run(h, &args)?;
    let id = job["id"].as_str().unwrap();
    ensure!(job["state"] == "armed" && job["stop_after"] == 1);
    ensure!(job["until"].as_i64().unwrap() > job["changed"].as_i64().unwrap());
    ensure!(run(h, &args)?["id"] == id);
    ensure!(!view(h)?.to_string().contains("private-step"));
    let names = run(h, &["dashboard", "--names"])?;
    let row = names["active"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["id"] == id)
        .unwrap();
    ensure!(
        row["can_check_in"] == true && row["source"] == "check_in" && row["name"] == "private-step"
    );
    for bad in [
        &["check-in", other, "--generation", "1"][..],
        &["check-in", id],
        &["check-in", id, "--generation", "2"],
        &["emit", id, "--generation", "1"],
        &["emit", id, "--generation", "1", "--ending", "completed"],
        &["listen", "--timeout", "0", "check-in", "test"],
        &[
            "watch",
            "--target",
            "wait",
            "--stop-after",
            "2",
            "check-in",
            "test",
        ],
        &[
            "watch",
            "--target",
            "wait",
            "--until",
            "9223372036854775807",
            "check-in",
            "test",
        ],
        &["watch", "--target", "wait", "check-in", "../secret"],
    ] {
        ensure!(run(h, bad).is_err());
    }
    ensure!(run(h, &["show", other])?["phase"] == "armed");
    let check = ["check-in", id, "--generation", "1"];
    let child = || {
        command(h, &check)
            .stdout(std::process::Stdio::piped())
            .spawn()
    };
    let (one, two) = (child()?, child()?);
    let mut accepted = 0;
    for result in [one.wait_with_output()?, two.wait_with_output()?] {
        ensure!(result.status.success());
        let v = serde_json::from_slice::<Value>(&result.stdout)?;
        ensure!(v["id"] == id && v["generation"] == 1);
        accepted += usize::from(v["recorded"].as_bool().unwrap());
    }
    ensure!(accepted == 1);
    let result = run(h, &["await", id, "--generation", "1", "--timeout", "0"])?;
    ensure!(result["state"] == "matched" && result["ending"].is_null());
    ensure!(view(h)?["recent"][0]["can_check_in"] == false);
    run(h, &["rearm", id, "--generation", "1"])?;
    ensure!(run(h, &["show", id]).is_err() && run(h, &check).is_err());
    let after = run(h, &["dashboard", "--names"])?;
    ensure!(!after.to_string().contains("private-step"));
    ensure!(after["recent"].as_array().unwrap().len() == 1 && after["recent"][0]["id"] == id);
    run(h, &["stop", other, "--generation", "1"])?;
    Ok(())
}

#[test]
fn a_stale_check_in_cannot_trigger_a_replacement_or_an_expired_wait() -> Result<()> {
    let t = tempfile::tempdir()?;
    let h = t.path();
    let (service, anchor) = first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let args = ["watch", "--target", "wait", "check-in", "review"];
    let job = run(h, &args)?;
    let old = job["id"].as_str().unwrap();
    run(h, &["stop", old, "--generation", "1", "--pending-only"])?;
    let next = run(h, &args)?;
    let new = next["id"].as_str().unwrap();
    ensure!(old != new && run(h, &["check-in", old, "--generation", "1"]).is_err());
    ensure!(run(h, &["show", new])?["phase"] == "armed");
    let file = h.join(ROOT).join("pending").join(new);
    let mut expired = serde_json::from_slice::<Value>(&fs::read(&file)?)?;
    run(h, &["stop", new, "--generation", "1"])?;
    run(
        h,
        &["stop", anchor["id"].as_str().unwrap(), "--generation", "1"],
    )?;
    drop(service);
    expired["until"] = 100.into();
    expired["since"] = 1.into();
    write_private(&file, &expired)?;
    ensure!(run(h, &["check-in", new, "--generation", "1"]).is_err());
    ensure!(run(h, &["show", new])?["emitted"] == false);
    Ok(())
}
