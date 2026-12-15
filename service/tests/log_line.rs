//! Only local, disposable logs. No app credentials or network services.
use agent_wake::sources::Source;
use anyhow::{Result, ensure};
use clap::Parser;
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};
mod support;
use support::{command, first, run, start};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    source: Source,
}

fn rule(log: &Path, mode: &str) -> Result<Source> {
    let mut rule = Cli::try_parse_from([
        "test",
        "log-line",
        log.to_str().unwrap(),
        "--text",
        "READY",
        "--match",
        mode,
    ])?
    .source;
    rule.normalize()?;
    Ok(rule)
}

fn append(file: &Path, bytes: &[u8]) -> Result<()> {
    File::options().append(true).open(file)?.write_all(bytes)?;
    Ok(())
}

#[test]
fn persisted_cursor_delivers_each_line_once_including_during_a_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let log = home.join("task log");
    fs::write(&log, "PrivateMarker\nold partial: ")?;
    let (service, _anchor) = first(home, &["watch", "--target", "wait", "signal", "anchor"])?;
    let arm = [
        "watch",
        "--target",
        "wait",
        "--stop-after",
        "2",
        "log-line",
        "task log",
        "--text",
        "PrivateMarker",
    ];
    let watcher = run(home, &arm)?;
    let id = watcher["id"].as_str().unwrap();
    ensure!(watcher["state"] == "armed");
    append(&log, b"PrivateMarker\nprivate payload\nPrivateMarker")?;
    ensure!(run(home, &arm)?["id"] == id);
    ensure!(run(home, &["show", id])?["phase"] == "armed");
    drop(service);
    append(&log, b"\r\nPrivateMarker\n")?;
    let _service = start(home)?;
    for generation in ["1", "2"] {
        let result = run(
            home,
            &["await", id, "--generation", generation, "--timeout", "10"],
        )?;
        ensure!(result["state"] == "matched" && result["ending"].is_null());
        for args in [
            &["show", id][..],
            &["dashboard", "--names"],
            &["list", "--all"],
        ] {
            let raw = command(home, args).output()?;
            let data = String::from_utf8_lossy(&raw.stdout);
            ensure!(
                raw.status.success()
                    && !data.contains("PrivateMarker")
                    && !data.contains("private payload")
            );
        }
        let record = home
            .join("Library/Application Support/Agent Wake/results")
            .join(id);
        let saved = fs::read_to_string(record)?;
        ensure!(!saved.contains("PrivateMarker") && !saved.contains("private payload"));
        ensure!(run(home, &["dashboard"])?["recent"][0]["source"] == "log_line");
        let closed = run(home, &["rearm", id, "--generation", generation])?;
        if generation == "2" {
            ensure!(closed["state"] == "finished");
        }
    }
    ensure!(run(home, &["show", id]).is_err());
    Ok(())
}

#[test]
fn old_and_partial_lines_do_not_match_and_chunk_boundaries_are_lossless() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let log = h.join("build.log");
    fs::write(&log, "READY\nREA")?;
    let rule = rule(&log, "exact")?;
    let mut cursor = rule.snapshot(h, None)?;
    append(&log, b"DY\nREADY suffix\nold READY\nready\n")?;
    ensure!(!rule.check(h, &mut cursor, 0, false)?);
    // Try every split point in a complete CRLF record. Include a second
    // match in the same write and consume it only on the next check.
    let ready = b"READY\r\n";
    for split in 0..ready.len() {
        let mut batch = vec![b'x'; 16384 - split - 1];
        batch.push(b'\n');
        batch.extend_from_slice(&ready[..split]);
        append(&log, &batch)?;
        ensure!(!rule.check(h, &mut cursor, 0, false)?);
        append(&log, &ready[split..])?;
        append(&log, b"READY\n")?;
        ensure!(rule.check(h, &mut cursor, 0, false)?);
        ensure!(rule.check(h, &mut cursor, 0, false)?);
        ensure!(!rule.check(h, &mut cursor, 0, false)?);
    }
    // Oversized partials must stay ignored even if the next write alone
    // would be accepted. Resume at the first complete new line.
    append(&log, &vec![b'_'; 65537])?;
    ensure!(!rule.check(h, &mut cursor, 0, false)?);
    append(&log, b"READY\n")?;
    ensure!(!rule.check(h, &mut cursor, 0, false)?);
    let mut across = vec![b'a'; 16380];
    across.extend_from_slice(b"\nREADY\r\n");
    append(&log, &across)?;
    ensure!(rule.check(h, &mut cursor, 0, false)?);
    ensure!(cursor.position as u64 == log.metadata()?.len());
    Ok(())
}

#[test]
fn prefix_suffix_and_privacy_are_literal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let log = h.join("build.log");
    for (mode, yes) in [("prefix", "READY: task\n"), ("suffix", "[time] READY\r\n")] {
        fs::write(&log, "")?;
        let rule = rule(&log, mode)?;
        let mut c = rule.snapshot(h, None)?;
        append(&log, b"\xff READY later\nREGEX.*\n")?;
        ensure!(!rule.check(h, &mut c, 0, false)?);
        append(&log, yes.as_bytes())?;
        ensure!(rule.check(h, &mut c, 0, false)?);
        let projection = serde_json::to_string(&(rule, c))?;
        ensure!(!projection.contains("READY") && !projection.contains("REGEX"));
    }
    for marker in ["", "   ", "ready\nnext", "\t", &"x".repeat(513)] {
        ensure!(
            run(
                h,
                &[
                    "listen",
                    "--timeout",
                    "0",
                    "log-line",
                    "build.log",
                    "--text",
                    marker
                ]
            )
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn discontinuity_or_untrusted_file_never_advances_the_checkpoint() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let log = h.join("events");
    for operation in [
        "truncate", "replace", "refill", "backlog", "link", "symlink", "writable",
    ] {
        fs::write(&log, "begin\n")?;
        let selector = rule(&log, "prefix")?;
        let mut cur = selector.snapshot(h, None)?;
        let original = cur.clone();
        let other = h.join(operation);
        match operation {
            "truncate" => fs::write(&log, "")?,
            "replace" => {
                fs::rename(&log, &other)?;
                fs::write(&log, "begin\nREADY\n")?;
            }
            "refill" => fs::write(&log, "other\nREADY\n")?,
            "backlog" => File::options()
                .write(true)
                .open(&log)?
                .set_len(9 * 1024 * 1024)?,
            "link" => fs::hard_link(&log, &other)?,
            "symlink" => {
                fs::rename(&log, &other)?;
                symlink(&other, &log)?;
                ensure!(rule(&log, "exact").is_err());
            }
            "writable" => fs::set_permissions(&log, fs::Permissions::from_mode(0o666))?,
            _ => unreachable!(),
        }
        ensure!(
            selector.check(h, &mut cur, 0, false).is_err(),
            "{operation}"
        );
        ensure!(cur == original);
        fs::remove_file(&log)?;
    }
    Ok(())
}

#[test]
fn rotation_leaves_a_reviewable_failure_without_dispatch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = dir.path();
    let log = h.join("events");
    fs::write(&log, "start\n")?;
    let (_service, job) = first(
        h,
        &[
            "watch", "--target", "wait", "log-line", "events", "--text", "READY",
        ],
    )?;
    let id = job["id"].as_str().unwrap();
    let next = h.join("next");
    fs::write(&next, "start\nREADY\n")?;
    fs::rename(&next, &log)?;
    let out = command(h, &["await", id, "--generation", "1", "--timeout", "8"]).output()?;
    ensure!(!out.status.success());
    let status = run(h, &["show", id])?;
    ensure!(status["phase"] == "failed" && status["emitted"] == false);
    Ok(())
}
