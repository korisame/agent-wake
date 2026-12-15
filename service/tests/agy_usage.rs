use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio};
use support::{command, first, run};
mod support;

fn submit(h: &Path, args: &[&str], data: &Value) -> Result<Option<Value>> {
    let mut child = command(h, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(data.to_string().as_bytes())?;
    let out = child.wait_with_output()?;
    ensure!(!String::from_utf8_lossy(&out.stderr).contains("test-marker-do-not-save"));
    if !out.status.success() {
        return Ok(None);
    }
    let result: Value = serde_json::from_slice(&out.stdout)?;
    ensure!(!result.to_string().contains("test-marker-do-not-save"));
    Ok(Some(result))
}
fn sample(values: Value) -> Value {
    json!({"status":"SUCCESS","conversation_id":"test-marker-do-not-save","response":"test-marker-do-not-save",
        "command":{"name":"usage","data":{"groups":[{"name":"test-marker-do-not-save","buckets":values}]}}})
}
fn report(f: f64) -> Value {
    sample(
        json!([{"id":"group-5h","remaining_fraction":f},{"id":"group-week","remaining_fraction":0.0}]),
    )
}
#[test]
fn samples_are_explicit_generation_scoped_and_edge_triggered() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let h = temp.path();
    let (_svc, _anchor) = first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let a = run(
        h,
        &[
            "watch",
            "--target",
            "wait",
            "agy-usage",
            "--bucket",
            "group-5h",
            "--percent",
            "99",
        ],
    )?;
    let id = a["id"].as_str().unwrap();
    let args = ["agy-sample", id, "--generation", "1"];
    ensure!(
        submit(h, &["agy-sample"], &report(0.5))?.unwrap()["remaining_fraction"]["group-5h"] == 0.5
    );
    ensure!(submit(h, &args, &report(0.0101))?.unwrap()["crossed"] == false);
    ensure!(run(h, &["show", id])?["phase"] == "armed");
    ensure!(submit(h, &args, &report(0.01))?.unwrap()["crossed"] == true);
    ensure!(submit(h, &args, &report(0.0))?.unwrap()["crossed"] == false);
    ensure!(run(h, &["await", id, "--generation", "1", "--timeout", "2"])?["state"] == "matched");
    run(h, &["rearm", id, "--generation", "1"])?;
    ensure!(submit(h, &args, &report(0.8))?.is_none());
    let args = ["agy-sample", id, "--generation", "2"];
    let mut failed = report(0.9);
    failed["status"] = json!("ERROR");
    for bad in [
        failed,
        report(-0.01),
        report(1.2),
        sample(json!([{"id":"group-week","remaining_fraction":1.0}])),
        sample(json!([{"id":"group-5h","remaining_count":12}])),
        sample(
            json!([{"id":"group-5h","remaining_fraction":0.1},{"id":"group-5h","remaining_fraction":0.9}]),
        ),
        json!({"command":{"data":"test-marker-do-not-save"}}),
    ] {
        ensure!(submit(h, &args, &bad)?.is_none());
    }
    ensure!(submit(h, &args, &report(0.005))?.unwrap()["crossed"] == false);
    ensure!(submit(h, &args, &report(0.6))?.unwrap()["crossed"] == false);
    ensure!(submit(h, &args, &report(0.0))?.unwrap()["crossed"] == true);
    let saved = run(h, &["show", id])?;
    ensure!(saved["phase"] == "matched" && !saved.to_string().contains("test-marker-do-not-save"));
    run(h, &["finish", id, "--generation", "2"])?;
    ensure!(submit(h, &args, &report(0.0))?.is_none());
    Ok(())
}

/// Opt in with a fresh first-party sample, never a fixture or an account key.
/// Chooses a reported bucket already at 1% usage if one is available.
#[test]
#[ignore = "requires a signed-in Antigravity CLI and a current usage sample"]
fn live_antigravity_quota() -> Result<()> {
    use std::process::Command;
    let temp = tempfile::tempdir()?;
    let h = temp.path();
    let response = Command::new("agy")
        .args(["usage", "--json"])
        .current_dir(h)
        .env_remove("LC_ALL")
        .env_remove("TZ")
        .stdin(Stdio::null())
        .output()?;
    ensure!(
        response.status.success(),
        "signed-in agy usage --json unavailable"
    );
    let data: Value = serde_json::from_slice(&response.stdout)?;
    let samples = submit(h, &["agy-sample"], &data)?.unwrap();
    let values = samples["remaining_fraction"].as_object().unwrap();
    let (bucket, remaining) = values
        .iter()
        .min_by(|a, b| a.1.as_f64().partial_cmp(&b.1.as_f64()).unwrap())
        .unwrap();
    let (_svc, registration) = first(
        h,
        &[
            "watch",
            "--target",
            "wait",
            "agy-usage",
            "--bucket",
            bucket,
            "--percent",
            "1",
        ],
    )?;
    let id = registration["id"].as_str().unwrap();
    let trigger = submit(h, &["agy-sample", id, "--generation", "1"], &data)?.unwrap();
    let high = remaining.as_f64().unwrap() <= 0.99;
    ensure!(trigger["crossed"] == high);
    if high {
        ensure!(
            run(
                h,
                &[
                    "await",
                    id,
                    "--generation",
                    "1",
                    "--finish",
                    "--timeout",
                    "3"
                ]
            )?["finished"]
                == true
        );
    } else {
        run(h, &["stop", id, "--generation", "1"])?;
    }
    ensure!(!command(h, &["show", id]).output()?.status.success());
    println!(
        "Antigravity fractional buckets: {}, threshold crossed: {}, retired: true",
        values.len(),
        high
    );
    Ok(())
}

#[test]
fn foreground_follows_final_turns_only_and_stops_with_its_watch() -> Result<()> {
    use agent_wake::events::Events;
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
    for cancel in [false, true] {
        let temp = tempfile::tempdir()?;
        let h = temp.path();
        let sid = uuid::Uuid::new_v4().to_string();
        let log = h
            .join(".gemini/antigravity-cli/brain")
            .join(&sid)
            .join(".system_generated/logs");
        let queries = h.join("queries");
        let cli = h.join(".local/bin/agy");
        fs::create_dir_all(cli.parent().unwrap())?;
        fs::create_dir_all(&log)?;
        fs::create_dir(&queries)?;
        let mut transcript = fs::File::create(log.join("transcript.jsonl"))?;
        let provider = format!(
            "#!/bin/sh\nset -eu\n[ \"$*\" = 'usage --json' ]\ncd \"$HOME/queries\"\nif [ ! -e first ];then touch first; echo '{}';else touch second; echo '{}';fi\n",
            report(0.8),
            report(0.0)
        );
        fs::write(&cli, provider)?;
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700))?;
        let (_svc, item) = first(
            h,
            &[
                "watch",
                "--target",
                "wait",
                "agy-usage",
                "--bucket",
                "group-5h",
            ],
        )?;
        let id = item["id"].as_str().unwrap();
        let mut events = Events::new()?;
        events.watch(&queries)?;
        let follower = command(
            h,
            &[
                "agy-follow",
                id,
                "--generation",
                "1",
                "--from-session",
                &sid,
                "--timeout",
                "12",
            ],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
        ensure!(events.wait(Duration::from_secs(6))? && queries.join("first").exists());
        if cancel {
            run(h, &["stop", id, "--generation", "1"])?;
        } else {
            writeln!(
                transcript,
                "{}",
                json!({"type":"PLANNER_RESPONSE","source":"MODEL","step_index":7,
                "status":"DONE","tool_calls":[{"name":"not-final"}],"content":"test-marker-do-not-save"})
            )?;
            let mut calls = Events::new()?;
            calls.watch(&queries)?;
            ensure!(!calls.wait(Duration::from_millis(260))? && !queries.join("second").exists());
            writeln!(
                transcript,
                "{}",
                json!({"type":"PLANNER_RESPONSE","source":"MODEL","step_index":8,
                "status":"DONE","content":"test-marker-do-not-save"})
            )?;
        }
        let out = follower.wait_with_output()?;
        ensure!(!String::from_utf8_lossy(&out.stderr).contains("test-marker-do-not-save"));
        ensure!(
            out.status.success() != cancel,
            "follower exited with {} (cancel={cancel}, second query={}): {}",
            out.status,
            queries.join("second").exists(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
        ensure!(queries.join("second").exists() != cancel);
        if !cancel {
            ensure!(serde_json::from_slice::<Value>(&out.stdout)?["crossed"] == true);
            ensure!(run(h, &["show", id])?["phase"] == "matched");
            run(h, &["finish", id, "--generation", "1"])?;
        }
    }
    Ok(())
}
