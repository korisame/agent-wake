//! Exercise the portable watchdog on every runner, including systems with timeout.
use anyhow::{Result, ensure};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
const LIMIT: &str = env!("CARGO_BIN_EXE_agent-wake-timeout");

fn limit() -> Command {
    let mut command = Command::new(LIMIT);
    command.env_clear().env("PATH", "/nonexistent");
    command
}

#[test]
fn packaging_timeout_preserves_piped_input() -> Result<()> {
    let release = std::path::Path::new(LIMIT).parent().unwrap();
    if !release.ends_with("release") {
        return Ok(());
    }
    let mut child = Command::new("/bin/sh")
        .args(["packaging/timeout.sh", "5", "/bin/cat"])
        .env_clear()
        .env("CARGO_TARGET_DIR", release.parent().unwrap())
        .env("PATH", "/nonexistent")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let expected = b"local sample\n\0second record";
    child.stdin.take().unwrap().write_all(expected)?;
    let output = child.wait_with_output()?;
    ensure!(output.status.success() && output.stdout == expected);
    Ok(())
}

#[test]
fn preserves_binary_input_error_output_arguments_and_status() -> Result<()> {
    let mut child = limit()
        .args([
            "-k",
            "1",
            "8",
            "/bin/sh",
            "-c",
            r#"/bin/cat; printf "%s" "$1" >&2; exit 37"#,
            "sh",
            "space * $(echo)",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let bytes = b"one\n\0second record\xff";
    child.stdin.take().unwrap().write_all(bytes)?;
    let out = child.wait_with_output()?;
    ensure!(out.status.code() == Some(37));
    ensure!(out.stdout == bytes && out.stderr == b"space * $(echo)");
    Ok(())
}

#[test]
fn very_fast_exit_signal_and_invalid_input_are_distinct() -> Result<()> {
    for _ in 0..16 {
        ensure!(limit().args(["5", "/usr/bin/true"]).status()?.success());
    }
    for (args, code) in [
        (&["1", "/bin/sh", "-c", "kill -TERM $$"][..], 143),
        (&["2", "/path/that/cannot/exist"], 127),
        (&["2", "/"], 126),
        (&["1"], 125),
        (&["0", "/usr/bin/true"], 125),
        (&["86401", "/usr/bin/true"], 125),
        (&["1.2", "/usr/bin/true"], 125),
        (&["-k", "61", "1", "/usr/bin/true"], 125),
        (&["-k", "0", "1", "/usr/bin/true"], 125),
    ] {
        let out = limit().args(args).output()?;
        ensure!(
            out.status.code() == Some(code),
            "expected {code}: {:?}",
            out.status
        );
        ensure!(out.stdout.is_empty());
    }
    Ok(())
}

#[test]
fn deadline_terminates_ignored_signals_and_descendants() -> Result<()> {
    let start = Instant::now();
    // If the grandchild keeps its inherited pipe open this will run for 15 seconds.
    let out = limit()
        .args([
            "-k",
            "1",
            "2",
            "/bin/sh",
            "-c",
            "trap '' TERM; /bin/sleep 15 & wait",
        ])
        .output()?;
    ensure!(out.status.code() == Some(124));
    ensure!((Duration::from_secs(2)..Duration::from_secs(12)).contains(&start.elapsed()));
    Ok(())
}

#[test]
fn external_termination_is_forwarded_to_the_private_group() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let proof = temp.path().join("received");
    let mut child = limit()
        .args([
            "-k",
            "1",
            "12",
            "/bin/sh",
            "-c",
            r#"trap 'printf done > "$1"; exit 0' TERM; /bin/sleep 10 & echo ready; wait"#,
            "sh",
        ])
        .arg(&proof)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut ready = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut ready)?;
    ensure!(ready == "ready\n");
    // SAFETY: this test owns the child and hasn't reaped it.
    ensure!(unsafe { libc::kill(child.id() as _, libc::SIGTERM) } == 0);
    ensure!(child.wait()?.code() == Some(143));
    ensure!(std::fs::read(proof)? == b"done");
    Ok(())
}

#[test]
fn readable_program_must_be_executable() -> Result<()> {
    let tmp = tempfile::NamedTempFile::new()?;
    tmp.as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    ensure!(limit().arg("3").arg(tmp.path()).status()?.code() == Some(126));
    Ok(())
}
