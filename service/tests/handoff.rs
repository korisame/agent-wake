//! Invalid configurations fail before requesting accessibility or starting a reader.
use anyhow::Result;
use std::process::Command;

fn reject(args: &[&str], reason: &str) -> Result<()> {
    let h = tempfile::tempdir()?;
    let out = Command::new(env!("CARGO_BIN_EXE_agent-wake"))
        .env_clear()
        .env("HOME", h.path())
        .current_dir(h.path())
        .args(args)
        .output()?;
    let message = String::from_utf8(out.stderr)?;
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(message.contains(reason), "expected {reason}: {message}");
    assert!(!message.contains("private-return"));
    let pending = h
        .path()
        .join("Library/Application Support/Agent Wake/pending");
    assert!(!pending.exists() || pending.read_dir()?.next().is_none());
    Ok(())
}

#[test]
fn reject_private_counter_inputs_without_echoing_them() -> Result<()> {
    for (key, value, reason) in [
        (
            "--origin",
            "https://private-return@example.org",
            "exact HTTPS origin",
        ),
        ("--path", "/inbox?private-return", "public path"),
        ("--label", "private-return@example.org", "public label"),
        ("--label", "private-return 12", "omit the current count"),
    ] {
        let mut args = [
            "web-badge-check",
            "--pid",
            "2",
            "--origin",
            "https://example.org",
            "--path",
            "/inbox",
            "--label",
            "Unread",
        ];
        let idx = args.iter().position(|p| *p == key).unwrap();
        args[idx + 1] = value;
        reject(&args, reason)?;
    }
    Ok(())
}

#[test]
fn refuse_ambiguous_or_sensitive_inputs() -> Result<()> {
    for origin in [
        "https://example.org/secret?private-return",
        "https://example.org#private-return",
        "https://private-return@example.org",
        "http://example.org",
        "https://*.example.org",
    ] {
        reject(
            &[
                "handoff-check",
                "--pid",
                "2",
                "--origin",
                origin,
                "--ready",
                "Open project",
            ],
            "exact HTTPS origin",
        )?;
    }
    for label in [
        "private-return@example.org",
        "private-return 4356",
        "private-return/secret",
    ] {
        reject(
            &[
                "handoff-check",
                "--pid",
                "2",
                "--origin",
                "https://example.org",
                "--ready",
                label,
            ],
            "public control",
        )?;
    }
    let check = [
        "handoff-check",
        "--pid",
        "2",
        "--origin",
        "https://example.org",
        "--ready",
        "Open project",
    ];
    for (option, value, why) in [
        (
            "--from-origin",
            "https://example.org/login?private-return",
            "exact HTTPS origin",
        ),
        ("--pending", "  Open    project ", "different"),
        ("--role", "textbox", "invalid value"),
        ("--reconcile-seconds", "1", "invalid value"),
        ("--reconcile-seconds", "61", "invalid value"),
    ] {
        let mut args = check.to_vec();
        args.extend([option, value]);
        reject(&args, why)?;
    }
    for pair in [
        ["--role", "heading"],
        ["--from-origin", "https://start.example.org"],
    ] {
        let mut args = check.to_vec();
        args.extend(pair);
        args.push("--when-enabled");
        reject(&args, "button on one origin")?;
    }
    Ok(())
}

#[test]
fn embedded_return_refuses_an_unrelated_codex_session() -> Result<()> {
    let session = uuid::Uuid::new_v4().to_string();
    reject(
        &[
            "watch",
            "--target",
            "codex",
            "--session",
            &session,
            "handoff",
            "--codex-iab",
            "--pid",
            "2",
            "--origin",
            "https://example.org",
            "--ready",
            "Open project",
        ],
        "original Codex thread",
    )?;
    reject(
        &[
            "watch",
            "--target",
            "agy",
            "--session",
            &session,
            "handoff",
            "--codex-iab",
            "--pid",
            "2",
            "--origin",
            "https://example.org",
            "--ready",
            "Open project",
        ],
        "original Codex turn",
    )?;
    Ok(())
}

#[test]
fn embedded_return_respects_local_only_mode() -> Result<()> {
    let h = tempfile::tempdir()?;
    let session = uuid::Uuid::new_v4().to_string();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_agent-wake"))
            .env_clear()
            .env("HOME", h.path())
            .env("CODEX_THREAD_ID", &session)
            .current_dir(h.path())
            .args(args)
            .output()
    };
    assert!(run(&["codex-delivery", "local"])?.status.success());
    let rejected = run(&[
        "watch",
        "--target",
        "codex",
        "handoff",
        "--codex-iab",
        "--pid",
        "2",
        "--origin",
        "https://example.org",
        "--ready",
        "Open project",
    ])?;
    assert!(!rejected.status.success());
    assert!(String::from_utf8(rejected.stderr)?.contains("use --target wait"));
    assert!(run(&["list", "--all"])?.stdout.is_empty());
    Ok(())
}

#[test]
fn bounded_one_shot_even_without_a_desktop() -> Result<()> {
    for (flag, value, msg) in [
        ("--per-message", "", "one-shot"),
        ("--stop-after", "2", "one-shot"),
        ("--until", "9223372036854775807", "one day"),
        ("--until", "1", "future"),
        ("--after", "5", "message index"),
    ] {
        let mut args = vec!["watch", "--target", "wait", flag];
        if !value.is_empty() {
            args.push(value);
        }
        args.extend([
            "handoff",
            "--pid",
            "2",
            "--origin",
            "https://example.org",
            "--ready",
            "Signed in",
        ]);
        reject(&args, msg)?;
    }
    reject(&["handoff-verify", "unbound"], "--generation")?;
    Ok(())
}
