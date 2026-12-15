//! A relative wait is converted exactly once. Client timeouts never extend it.
use anyhow::Result;
use serde_json::Value;
use std::time::UNIX_EPOCH;
mod support;
use support::{command, first, run};

#[test]
fn retries_and_rearm_keep_the_original_deadline() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    let (_service, _anchor) = first(home, &["watch", "--target", "wait", "signal", "anchor"])?;
    let register = |duration: &str| {
        run(
            home,
            &[
                "watch",
                "--target",
                "wait",
                "--for",
                duration,
                "--stop-after",
                "2",
                "signal",
                "sample",
            ],
        )
    };
    let before = UNIX_EPOCH.elapsed()?.as_secs();
    let first = register("15m")?;
    let id = first["id"].as_str().unwrap();
    let end = first["until"].as_u64().unwrap();
    assert!((before + 900..=UNIX_EPOCH.elapsed()?.as_secs() + 900).contains(&end));
    let out = command(home, &["await", id, "--timeout", "1s"]).output()?;
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("timeout"));
    let again = register("900")?;
    assert_eq!(again["id"], id);
    assert_eq!(again["until"], end);
    assert!(register("1h").is_err());
    let cfg = run(
        home,
        &[
            "mcp",
            "--id",
            id,
            "--generation",
            "1",
            "--config",
            "stdio",
            "--timeout",
            "2m",
        ],
    )?;
    let args = cfg["mcpServers"]["agent_wake"]["args"].as_array().unwrap();
    assert!(
        args.windows(2)
            .any(|v| v[0] == "--timeout" && v[1] == "120")
    );
    run(home, &["emit", id, "--generation", "1"])?;
    let second = run(home, &["rearm", id, "--generation", "1"])?;
    assert_eq!(second["generation"], 2);
    assert_eq!(second["until"], end);
    let same = register("900s")?;
    assert_eq!(same["id"], id);
    assert_eq!(same["generation"], 2);
    assert_eq!(same["until"], end);
    run(home, &["stop", id, "--generation", "2"])?;
    Ok(())
}

#[test]
fn consumer_and_registration_limits_are_independent() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    let (_service, _anchor) = first(home, &["watch", "--target", "wait", "signal", "anchor"])?;
    let job = run(
        home,
        &[
            "watch", "--target", "wait", "--for", "3s", "signal", "sample",
        ],
    )?;
    let id = job["id"].as_str().unwrap();
    let out = command(home, &["await", id, "--generation", "1", "--timeout", "1m"]).output()?;
    assert!(!out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout)?["state"],
        "expired"
    );
    assert!(run(home, &["emit", id, "--generation", "1"]).is_err());
    run(home, &["finish", id, "--generation", "1"])?;
    Ok(())
}

#[test]
fn invalid_windows_fail_before_registration() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let h = temp.path();
    for args in [
        &["watch", "--target", "wait", "--for", "0", "signal", "zero"][..],
        &[
            "watch",
            "--target",
            "wait",
            "--for",
            "1d",
            "--until",
            "9999999999",
            "signal",
            "both",
        ],
        &[
            "watch", "--target", "wait", "--for", "2d", "check-in", "manual",
        ],
        &[
            "watch",
            "--target",
            "wait",
            "--for",
            "9223372036854775807",
            "signal",
            "overflow",
        ],
        &["listen", "--timeout", "25h", "file", "no"],
    ] {
        assert!(run(h, args).is_err());
    }
    assert_eq!(run(h, &["list", "--all"])?, Value::Null);
    assert_eq!(
        run(h, &["listen", "--timeout", "0s", "file", "example"])?["state"],
        "checked"
    );
    Ok(())
}
