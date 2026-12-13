//! Exercise the public CLI with one kqueue, disposable state and real processes.
mod support;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use support::{command, first, run};

fn reference(arm: &Value) -> Result<String> {
    Ok(format!(
        "{}@{}",
        arm["id"].as_str().context("id")?,
        arm["generation"]
    ))
}

fn snapshot(h: &Path, mode: &str, members: &[&str], success: bool) -> Result<Value> {
    let output = command(h, &["await-set", "--mode", mode, "--timeout", "0"])
        .args(members)
        .output()?;
    ensure!(output.status.success() == success);
    let s = String::from_utf8(output.stdout)?;
    ensure!(
        !s.contains("private")
            && !s.contains("Library")
            && !s.contains("cursor")
            && members
                .iter()
                .all(|m| !s.contains(m.split('@').next().unwrap()))
    );
    let r: Value = serde_json::from_str(&s)?;
    assert_eq!(r["mode"], mode);
    assert_eq!(r["items"].as_array().unwrap().len(), members.len());
    Ok(r)
}

#[test]
fn any_and_all_are_non_consuming_and_decouple_outcome_from_delivery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let (_svc, file) = first(h, &["watch", "--target", "wait", "file", "private.data"])?;
    let signal = run(h, &["watch", "--target", "wait", "signal", "private-job"])?;
    let id = signal["id"].as_str().unwrap();
    let a = reference(&file)?;
    let b = reference(&signal)?;
    let refs = &[a.as_str(), b.as_str()];
    assert_eq!(snapshot(h, "any", refs, false)?["state"], "timeout");
    run(h, &["emit", id, "--generation", "1", "--ending", "failed"])?;
    let any = snapshot(h, "any", refs, true)?;
    assert_eq!(any["state"], "matched");
    assert_eq!(
        any["items"],
        json!([
            {"slot":1,"state":"pending","generation":1,"ending":null},
            {"slot":2,"state":"matched","generation":1,"ending":"failed"}
        ])
    );
    let partial = snapshot(h, "all", refs, false)?;
    assert_eq!(partial["state"], "timeout");
    assert_eq!(partial["items"], any["items"]);
    let waiter = command(h, &["await-set", "--mode", "all", "--timeout", "5", &a, &b])
        .stdout(Stdio::piped())
        .spawn()?;
    std::fs::write(h.join("private.data"), "private content")?;
    let done = waiter.wait_with_output()?;
    ensure!(done.status.success());
    let report: Value = serde_json::from_slice(&done.stdout)?;
    assert_eq!(report["state"], "matched");
    assert_eq!(report["items"][0]["state"], "matched");
    assert_eq!(report["items"][1]["ending"], "failed");
    assert_eq!(report, snapshot(h, "all", refs, true)?);
    let reverse = snapshot(h, "any", &[&b, &a], true)?;
    assert_eq!(reverse["items"][0]["ending"], "failed");
    assert_eq!(reverse["items"][1]["state"], "matched");
    for job in [&signal, &file] {
        let id = job["id"].as_str().unwrap();
        assert_eq!(run(h, &["show", id])?["phase"], "matched");
        run(h, &["finish", id, "--generation", "1"])?;
    }
    Ok(())
}

#[test]
fn reject_ambiguous_stale_unknown_or_direct_members_before_observation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let (_svc, first) = first(h, &["watch", "--target", "wait", "signal", "private-label"])?;
    let second = run(h, &["watch", "--target", "wait", "signal", "private-other"])?;
    // Keep an unrelated direct-delivery record in a stopped, disposable
    // service so validation can be exercised without launching any client.
    let third = run(
        h,
        &["watch", "--target", "wait", "signal", "private-direct"],
    )?;
    drop(_svc);
    let path = h
        .join("Library/Application Support/Agent Wake/pending")
        .join(third["id"].as_str().unwrap());
    let mut record: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    record["session"] = json!(uuid::Uuid::new_v4().to_string());
    record["target"] = json!("codex");
    std::fs::write(&path, serde_json::to_vec(&record)?)?;
    let direct = reference(&third)?;
    let a = reference(&first)?;
    let b = reference(&second)?;
    let id = second["id"].as_str().unwrap();
    let wrong = [
        &a,
        &direct,
        &format!("{id}@2"),
        &format!("{id}@0"),
        &format!("{id}@01"),
        &format!("{id}@+1"),
        &format!("{id}@1@1"),
        &format!("{id}@4294967296"),
        id,
        "bad@1",
    ];
    for invalid in wrong {
        for args in [
            vec!["await-set", "--timeout", "0"],
            vec!["mcp-set", "--config", "claude"],
        ] {
            let r = command(h, &args)
                .args(["--mode", "all", &a, invalid])
                .output()?;
            ensure!(
                !r.status.success() && r.stdout.is_empty(),
                "invalid member was accepted"
            );
        }
    }
    let too_few = command(h, &["await-set", "--mode", "any", "--timeout", "0", &a]).output()?;
    ensure!(!too_few.status.success() && too_few.stdout.is_empty());
    assert_eq!(run(h, &["show", id])?["phase"], "armed");
    run(h, &["finish", id, "--generation", "1"])?;
    let vanished =
        command(h, &["await-set", "--mode", "any", "--timeout", "0", &b, &a]).output()?;
    ensure!(!vanished.status.success() && vanished.stdout.is_empty());
    Ok(())
}

#[test]
fn one_snapshot_covers_the_service_limit_and_never_omits_ready_members() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let (_svc, start) = first(h, &["watch", "--target", "wait", "signal", "private-start"])?;
    let mut arms = vec![start];
    for n in 1..64 {
        arms.push(run(
            h,
            &[
                "watch",
                "--target",
                "wait",
                "signal",
                &format!("private-{n}"),
            ],
        )?);
    }
    let keys = arms.iter().map(reference).collect::<Result<Vec<_>>>()?;
    let refs = keys.iter().map(String::as_str).collect::<Vec<_>>();
    let too_many = command(h, &["await-set", "--mode", "any", "--timeout", "0"])
        .args(&refs)
        .arg(&keys[0])
        .output()?;
    ensure!(!too_many.status.success() && too_many.stdout.is_empty());
    for slot in [0, 31, 63] {
        run(
            h,
            &[
                "emit",
                arms[slot]["id"].as_str().unwrap(),
                "--generation",
                "1",
            ],
        )?;
    }
    let result = snapshot(h, "any", &refs, true)?;
    for (index, item) in result["items"].as_array().unwrap().iter().enumerate() {
        let state = if [0, 31, 63].contains(&index) {
            "matched"
        } else {
            "pending"
        };
        assert_eq!(
            *item,
            json!({"slot":index+1,"generation":1,"state":state,"ending":null})
        );
    }
    assert_eq!(snapshot(h, "all", &refs, false)?["state"], "timeout");
    Ok(())
}
