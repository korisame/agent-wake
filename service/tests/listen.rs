//! No service, GUI client or dynamic registration in these tests.
use agent_wake::events::Events;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
#[allow(dead_code)]
mod support;
use support::{command, run};

fn clean(h: &Path) -> Result<()> {
    ensure!(!h.join("Library/Application Support/Agent Wake").exists());
    Ok(())
}

fn with_producer(
    h: &Path,
    source: &[&str],
    action: impl FnOnce(&Events) -> Result<()>,
) -> Result<Value> {
    let args = [&["listen", "--timeout", "4", "--ready"][..], source].concat();
    let mut child = command(h, &args).stdout(Stdio::piped()).spawn()?;
    let mut input = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    input.read_line(&mut line)?;
    ensure!(serde_json::from_str::<Value>(&line)?["state"] == "listening");
    ensure!(input.buffer().is_empty());
    let pending = Events::new()?;
    pending.readable(input.get_ref())?;
    if let Err(error) = action(&pending) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    line.clear();
    input.read_line(&mut line)?;
    ensure!(child.wait()?.success());
    ensure!(input.fill_buf()?.is_empty());
    clean(h)?;
    Ok(serde_json::from_str(&line)?)
}

#[test]
fn a_new_log_line_requires_a_complete_record_and_keeps_text_local() -> Result<()> {
    use std::io::Write;
    let d = tempfile::tempdir()?;
    let h = d.path();
    let path = h.join("build.log");
    fs::write(&path, "Compiled ✓\n")?;
    let result = with_producer(
        h,
        &[
            "log-line",
            "build.log",
            "--text",
            "Compiled ✓",
            "--match",
            "suffix",
        ],
        |ev| {
            let mut log = fs::File::options().append(true).open(&path)?;
            log.write_all("[01] Compiled ✓ (old)\n[02] Compiled ✓".as_bytes())?;
            ensure!(!ev.wait(Duration::from_millis(120))?);
            log.write_all(b"\r\n")?;
            Ok(())
        },
    )?;
    ensure!(result == json!({"state":"matched","source":"log_line"}));
    Ok(())
}

#[test]
fn a_file_producer_can_act_as_soon_as_it_sees_ready() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let path = h.join("private-report");
    let result = with_producer(h, &["file", "private-report"], |_| {
        fs::write(h.join("part"), "private")?;
        fs::rename(h.join("part"), path)?;
        Ok(())
    })?;
    ensure!(result == json!({"source":"file","state":"matched"}));
    Ok(())
}

#[test]
fn an_artifact_must_pass_quiet_length_and_digest_in_the_foreground() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let path = h.join("job");
    let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let start = Instant::now();
    let result = with_producer(
        h,
        &[
            "artifact",
            "job",
            "--quiet-ms",
            "120",
            "--sha256",
            digest,
            "--bytes",
            "3",
        ],
        |pending| {
            fs::write(&path, "xyz")?;
            ensure!(!pending.wait(Duration::from_millis(260))?);
            fs::write(h.join("correct"), "abc")?;
            fs::rename(h.join("correct"), &path)?;
            Ok(())
        },
    )?;
    ensure!(start.elapsed() >= Duration::from_millis(375));
    ensure!(result == json!({"source":"artifact","state":"matched"}));
    Ok(())
}

#[test]
fn one_time_markers_return_only_a_hint_in_both_sync_folder_layouts() -> Result<()> {
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(b"ready"));
    for folder in [
        "Library/CloudStorage/Example - Business/Signals",
        "Library/Mobile Documents/com~apple~CloudDocs/Signals",
    ] {
        // Simulate the local side only. No cloud client or network needed.
        let d = tempfile::tempdir()?;
        let h = d.path();
        let inbox = h.join(folder);
        fs::create_dir_all(&inbox)?;
        let marker = inbox.join(format!("{}.txt", uuid::Uuid::new_v4()));
        let staged = inbox.join("in-progress");
        fs::write(&marker, b"ready")?;
        let start = Instant::now();
        let result = with_producer(
            h,
            &[
                "artifact",
                marker.to_str().unwrap(),
                "--quiet-ms",
                "120",
                "--bytes",
                "5",
                "--sha256",
                &digest,
            ],
            |pending| {
                // Baseline, other workflows and same-length corruption must
                // not wake this consumer even after the quiet period.
                fs::write(inbox.join("other.txt"), b"ready")?;
                ensure!(!pending.wait(Duration::from_millis(240))?);
                fs::write(&marker, b"wrong")?;
                ensure!(!pending.wait(Duration::from_millis(240))?);
                fs::write(&staged, b"ready")?;
                fs::rename(&staged, &marker)?;
                Ok(())
            },
        )?;
        ensure!(start.elapsed() >= Duration::from_millis(590));
        ensure!(result == json!({"source":"artifact","state":"matched"}));
        ensure!(fs::read(&marker)? == b"ready");
    }
    Ok(())
}

#[test]
fn idle_timeout_validation_and_dry_check_are_distinct() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    ensure!(
        run(h, &["listen", "--timeout", "0", "file", "test"])?
            == json!({"source":"file","state":"checked"})
    );
    for args in [
        &["listen", "--timeout", "1", "signal", "job"][..],
        &["listen", "--timeout", "0", "agy-usage", "--bucket", "model"],
        &["listen", "--after", "1", "file", "test"],
        &[
            "listen",
            "--timeout",
            "0",
            "window-badge",
            "--pid",
            "0",
            "--label",
            "Telegram",
        ],
        &["listen", "--timeout", "86401", "file", "test"],
    ] {
        let out = command(h, args).output()?;
        ensure!(!out.status.success() && out.status.code() != Some(124) && out.stdout.is_empty());
    }
    let out = command(h, &["listen", "--timeout", "1", "file", "test"]).output()?;
    ensure!(out.status.code() == Some(124) && out.stderr.is_empty());
    ensure!(
        serde_json::from_slice::<Value>(&out.stdout)? == json!({"source":"file","state":"timeout"})
    );
    clean(h)
}
#[test]
fn parent_guard_requires_the_direct_caller_and_keeps_normal_matches() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let pid = std::process::id().to_string();
    for other in ["0", "1", "2147483648", "2147483647"] {
        let rejected = command(
            h,
            &[
                "listen",
                "--timeout",
                "0",
                "--parent-pid",
                other,
                "file",
                "done",
            ],
        )
        .output()?;
        ensure!(!rejected.status.success() && rejected.stdout.is_empty());
    }
    let report = with_producer(h, &["--parent-pid", &pid, "file", "done"], |_| {
        fs::write(h.join("done"), "ok")?;
        Ok(())
    })?;
    ensure!(report == json!({"source":"file","state":"matched"}));
    clean(h)
}

#[test]
fn losing_the_parent_releases_an_idle_wait_without_publishing_an_event() -> Result<()> {
    use std::process::Command;
    let d = tempfile::tempdir()?;
    let h = d.path();
    let mut owner = Command::new("/bin/sh")
        .current_dir(h)
        .env_clear()
        .env("HOME", h)
        .args([
            "-c",
            r#"
            "$1" listen --timeout 8 --ready --parent-pid "$$" file done &
            read -r _ || :
            exit 0
        "#,
            "owner",
            env!("CARGO_BIN_EXE_agent-wake"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut lines = BufReader::new(owner.stdout.take().unwrap());
    let mut line = String::new();
    lines.read_line(&mut line)?;
    ensure!(serde_json::from_str::<Value>(&line)?["state"] == "listening");
    let eof = Events::new()?;
    eof.readable(lines.get_ref())?;
    drop(owner.stdin.take());
    ensure!(owner.wait()?.success());
    ensure!(eof.wait(Duration::from_secs(4))?);
    ensure!(lines.fill_buf()?.is_empty());
    clean(h)
}

#[test]
fn cancellation_wakes_an_idle_subscription_and_never_prints_a_match() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let mut child = command(
            h,
            &["listen", "--timeout", "5", "--ready", "file", "pending"],
        )
        .stdout(Stdio::piped())
        .spawn()?;
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        ensure!(serde_json::from_str::<Value>(&lines.next().unwrap()?)?["state"] == "listening");
        let start = Instant::now();
        // SAFETY: positive PID of our own unreaped child. No process group.
        ensure!(unsafe { libc::kill(child.id() as i32, sig) } == 0);
        ensure!(child.wait()?.code() == Some(128 + sig));
        ensure!(start.elapsed() < Duration::from_secs(3));
        ensure!(lines.next().is_none());
    }
    clean(h)
}
#[test]
fn process_exit_is_a_signal_and_not_an_exit_status() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut proc = std::process::Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .spawn()?;
    let id = proc.id().to_string();
    let result = with_producer(d.path(), &["process", "--pid", &id], |_| {
        drop(proc.stdin.take());
        ensure!(proc.wait()?.success());
        Ok(())
    })?;
    ensure!(result == json!({"source":"process","state":"matched"}));
    Ok(())
}
