//! Real local kqueue and host reader tests, never a user's Downloads folder.
use agent_wake::{
    arrival::{Arrival, Tracker},
    events::Events,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::symlink,
    process::Stdio,
    time::{Duration, Instant},
};
mod support;
use support::{command, first, run};

#[test]
fn new_final_file_resolves_privately_and_duplicate_registration_keeps_the_baseline() -> Result<()> {
    let d = tempfile::tempdir()?;
    let dir = d.path().canonicalize()?;
    let home = dir.as_path();
    let inbox = home.join("drop");
    fs::create_dir(&inbox)?;
    let old = inbox.join("report-private-before.csv");
    fs::write(&old, "BASE")?;
    let (_service, _anchor) = first(home, &["watch", "--target", "wait", "signal", "anchor"])?;
    let arm = [
        "watch",
        "--target",
        "wait",
        "--stop-after",
        "2",
        "arrival",
        "drop",
        "--extension",
        ".CSV",
        "--prefix",
        "report-",
        "--quiet-ms",
        "180",
        "--bytes",
        "4",
    ];
    let watch = run(home, &arm)?;
    let id = watch["id"].as_str().unwrap();
    ensure!(watch["state"] == "armed" && watch["reader"].is_number());
    let mut ev = Events::new()?;
    ev.watch(
        &home
            .join("Library/Application Support/Agent Wake/pending")
            .join(id),
    )?;
    fs::write(&old, "EDIT")?;
    fs::write(inbox.join("other.csv"), "MISS")?;
    fs::write(inbox.join("report-private.part"), "DATA")?;
    fs::create_dir(inbox.join("report-directory.csv"))?;
    symlink(&old, inbox.join("report-link.csv"))?;
    ensure!(run(home, &arm)?["id"] == id);
    ensure!(!ev.wait(Duration::from_millis(300))?);
    ensure!(run(home, &["arrival-path", id, "--generation", "1"]).is_err());
    let output = inbox.join("report-private-first.csv");
    fs::write(&output, "")?;
    ensure!(!ev.wait(Duration::from_millis(210))?);
    fs::write(&output, "x")?;
    ensure!(!ev.wait(Duration::from_millis(210))?);
    // Only the file itself changes here. The directory subscription alone
    // would never notice completion of the earlier empty file.
    let start = Instant::now();
    fs::write(&output, "DONE")?;
    let result = run(home, &["await", id, "--generation", "1", "--timeout", "6"])?;
    ensure!(result["state"] == "matched" && start.elapsed() >= Duration::from_millis(170));
    ensure!(result.get("path").is_none());
    ensure!(run(home, &["arrival-path", id, "--generation", "1"])? == json!({"path":output}));
    for args in [&["show", id][..], &["dashboard"], &["list", "--all"]] {
        let raw = command(home, args).output()?;
        ensure!(raw.status.success() && !String::from_utf8_lossy(&raw.stdout).contains("private-"));
    }
    let output2 = inbox.join("report-private-next.CSV");
    fs::rename(inbox.join("report-private.part"), &output2)?;
    // This file already exists when the new reader starts. Re-arm must
    // preserve the original baseline, and must not redeliver the first file.
    run(home, &["rearm", id, "--generation", "1"])?;
    ensure!(run(home, &["arrival-path", id, "--generation", "1"]).is_err());
    ensure!(
        run(home, &["await", id, "--generation", "2", "--timeout", "6"])?["state"] == "matched"
    );
    ensure!(run(home, &["arrival-path", id, "--generation", "2"])? == json!({"path":output2}));
    fs::write(&output2, "changed")?;
    ensure!(run(home, &["arrival-path", id, "--generation", "2"]).is_err());
    ensure!(
        run(
            home,
            &[
                "await",
                id,
                "--generation",
                "2",
                "--finish",
                "--timeout",
                "1"
            ]
        )
        .is_err()
    );
    ensure!(run(home, &["show", id])?["phase"] == "matched");
    run(home, &["stop", id, "--generation", "2"])?;
    ensure!(run(home, &["show", id]).is_err());
    Ok(())
}

#[test]
fn two_independent_arrivals_survive_an_unrelated_writer_and_a_new_reader() -> Result<()> {
    let d = tempfile::tempdir()?;
    let inbox = d.path().canonicalize()?;
    let rule = Arrival {
        directory: inbox.clone(),
        extension: "pdf".into(),
        prefix: None,
        quiet_ms: 110,
        bytes: None,
    };
    let mut cur = rule.snapshot()?;
    let busy = inbox.join("busy.pdf");
    let first = inbox.join("invoice.pdf");
    fs::write(&busy, "A")?;
    fs::write(&first, "test")?;
    let mut tracker = Tracker::default();
    let check = |tracker: &mut Tracker, cur: &mut agent_wake::sources::Cursor, g| {
        tracker.check(&rule, g, cur, &mut Events::new()?)
    };
    ensure!(!check(&mut tracker, &mut cur, 1)?.0);
    std::thread::sleep(Duration::from_millis(140));
    fs::write(&busy, "AA")?;
    ensure!(check(&mut tracker, &mut cur, 1)?.0);
    ensure!(rule.resolve(&cur)? == first);
    let mut next = Tracker::default();
    ensure!(!check(&mut next, &mut cur, 2)?.0);
    std::thread::sleep(Duration::from_millis(140));
    ensure!(check(&mut next, &mut cur, 2)?.0);
    ensure!(rule.resolve(&cur)? == busy);
    fs::write(&busy, "unedited identity")?;
    ensure!(check(&mut next, &mut cur, 3)? == (false, None));
    let final_path = inbox.join("next.pdf");
    fs::write(&final_path, "another")?;
    ensure!(!check(&mut next, &mut cur, 3)?.0);
    std::thread::sleep(Duration::from_millis(140));
    let mut restarted = Tracker::default();
    ensure!(!check(&mut restarted, &mut cur, 3)?.0);
    std::thread::sleep(Duration::from_millis(140));
    ensure!(check(&mut restarted, &mut cur, 3)?.0);
    ensure!(rule.resolve(&cur)? == final_path);
    Ok(())
}

#[test]
fn foreground_paths_are_opt_in_and_skip_partials_links_and_hidden_files() -> Result<()> {
    for reveal in [false, true] {
        let temp = tempfile::tempdir()?;
        let h = temp.path();
        let drop = h.join("drop");
        fs::create_dir(&drop)?;
        let mut args = vec!["listen", "--ready", "--timeout", "5"];
        if reveal {
            args.push("--include-path");
        }
        args.extend(["arrival", "drop", "--extension", "pdf", "--quiet-ms", "120"]);
        let mut child = command(h, &args).stdout(Stdio::piped()).spawn()?;
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        ensure!(
            serde_json::from_str::<Value>(&lines.next().unwrap()?)?
                == json!({"source":"arrival","state":"listening"})
        );
        let ignored = h.join("private");
        fs::write(&ignored, "do not disclose")?;
        fs::hard_link(&ignored, drop.join("alias.pdf"))?;
        symlink(&ignored, drop.join("linked.pdf"))?;
        for leaf in [
            ".hidden.pdf",
            "~$lock.pdf",
            "draft.pdf.part",
            "test.pdf.crdownload",
            "a\nb.pdf",
        ] {
            fs::write(drop.join(leaf), "skip")?;
        }
        std::thread::sleep(Duration::from_millis(260));
        ensure!(child.try_wait()?.is_none());
        let output = drop.join("prêt 02.PDF");
        fs::rename(drop.join("draft.pdf.part"), &output)?;
        let matched: Value = serde_json::from_str(&lines.next().unwrap()?)?;
        ensure!(child.wait()?.success());
        let mut expected = json!({"source":"arrival","state":"matched"});
        if reveal {
            expected["path"] = json!(output.canonicalize()?);
        }
        ensure!(matched == expected);
        ensure!(!h.join("Library/Application Support/Agent Wake").exists());
    }
    Ok(())
}

#[test]
fn bounds_and_changed_directory_bindings_fail_closed() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    fs::create_dir(h.join("in"))?;
    symlink(h.join("in"), h.join("link"))?;
    for args in [
        &["arrival", "link", "--extension", "pdf"][..],
        &["arrival", "in", "--extension", "*.pdf"],
        &["arrival", "in", "--extension", "CRDOWNLOAD"],
        &["arrival", "in", "--extension", "csv", "--prefix", "*"],
        &["arrival", "in", "--extension", "csv", "--prefix", "../"],
        &["arrival", "in", "--extension", "csv", "--quiet-ms", "99"],
        &["--include-path", "file", "known"],
    ] {
        ensure!(run(h, &[&["listen", "--timeout", "0"][..], args].concat()).is_err());
    }
    let rule = Arrival {
        directory: h.join("in").canonicalize()?,
        extension: "csv".into(),
        prefix: None,
        quiet_ms: 110,
        bytes: None,
    };
    let mut cur = rule.snapshot()?;
    fs::rename(h.join("in"), h.join("moved"))?;
    fs::create_dir(h.join("in"))?;
    let mut tracking = Tracker::default();
    ensure!(
        tracking
            .check(&rule, 1, &mut cur, &mut Events::new()?)
            .is_err()
    );
    let mut baseline = rule.snapshot()?;
    for i in 0..65 {
        fs::write(h.join(format!("in/{i}.csv")), "ok")?;
    }
    ensure!(
        tracking
            .check(&rule, 1, &mut baseline, &mut Events::new()?)
            .is_err()
    );
    for i in 65..257 {
        fs::write(h.join(format!("in/{i}.csv")), "ok")?;
    }
    ensure!(rule.snapshot().is_err());
    Ok(())
}
