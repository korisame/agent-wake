//! Native stop callbacks are ordinary local hints. They must never become
//! instructions or put session content into a watch or a hook response.
use anyhow::Result;
use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio};
mod support;
use support::{command, run};
use uuid::Uuid;

fn submit(home: &Path, args: &[&str], input: &Value) -> Result<()> {
    let mut child = command(home, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    writeln!(child.stdin.take().unwrap(), "{input}")?;
    let out = child.wait_with_output()?;
    assert!(out.status.success() && out.stderr.is_empty());
    assert_eq!(out.stdout, b"{}\n");
    Ok(())
}

#[test]
fn native_stops_are_exact_private_and_generation_bound() -> Result<()> {
    let t = tempfile::tempdir()?;
    let h = t.path();
    let (_service, _anchor) =
        support::first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let sid = Uuid::new_v4().to_string();
    let other = Uuid::new_v4().to_string();
    for client in ["copilot", "gemini"] {
        let arm = run(
            h,
            &[
                "watch",
                "--target",
                "wait",
                "--stop-after",
                "2",
                "signal",
                client,
            ],
        )?;
        let id = arm["id"].as_str().unwrap();
        let args = [
            "turn-hook",
            "--client",
            client,
            "--from-session",
            &sid,
            "--id",
            id,
            "--generation",
            "1",
        ];
        let config = [args.as_slice(), &["--config"]].concat();
        let value = run(h, &config)?;
        let cmd = if client == "copilot" {
            assert_eq!(value["version"], 1);
            &value["hooks"]["agentStop"][0]["bash"]
        } else {
            &value["hooks"]["AfterAgent"][0]["hooks"][0]["command"]
        };
        let cmd = cmd.as_str().unwrap();
        assert!(cmd.ends_with(&args.join(" ")));
        let gemini = json!({"hook_event_name":"AfterAgent","session_id":sid,"stop_hook_active":false,"prompt":"discard-me","prompt_response":"discard-me"});
        let copilot = json!({"sessionId":sid,"stopReason":"end_turn","stop_hook_active":false,"transcriptPath":"discard-me"});
        let (good, wrong) = if client == "gemini" {
            (gemini, copilot)
        } else {
            (copilot, gemini)
        };
        submit(h, &args, &wrong)?;
        let key = if client == "gemini" {
            "session_id"
        } else {
            "sessionId"
        };
        for (name, val) in [
            (key, json!(other)),
            ("stop_hook_active", json!(true)),
            ("agentId", json!("child")),
            ("agent_type", json!("child")),
        ] {
            let mut bad = good.clone();
            bad[name] = val;
            submit(h, &args, &bad)?;
        }
        let status = run(h, &["show", id])?;
        assert!(!status["emitted"].as_bool().unwrap());
        submit(h, &args, &good)?;
        let seen = run(h, &["await", id, "--generation", "1", "--timeout", "5"])?;
        assert_eq!(seen["ending"], "completed");
        let first = run(h, &["show", id])?;
        let text = first.to_string();
        assert!(!text.contains("discard-me") && !text.contains(&sid));
        submit(h, &args, &good)?;
        assert_eq!(run(h, &["show", id])?, first);
        assert!(run(h, &config).is_err());
        run(h, &["rearm", id, "--generation", "1"])?;
        submit(h, &args, &good)?;
        assert_eq!(run(h, &["show", id])?["emitted"], false);
        assert!(run(h, &["emit", id]).is_err());
        let mut next = args;
        next[8] = "2";
        submit(h, &next, &good)?;
        let end = run(h, &["rearm", id, "--generation", "2"])?;
        assert_eq!(end["state"], "finished");
        submit(h, &args, &good)?;
        assert!(run(h, &["show", id]).is_err());
    }
    Ok(())
}

#[test]
fn native_stop_rejects_unrelated_sources_and_malformed_commands() -> Result<()> {
    let t = tempfile::tempdir()?;
    let h = t.path();
    let (_service, arm) = support::first(h, &["watch", "--target", "wait", "check-in", "human"])?;
    let sid = Uuid::new_v4().to_string();
    let id = arm["id"].as_str().unwrap();
    let mut args = [
        "turn-hook",
        "--client",
        "copilot",
        "--from-session",
        &sid,
        "--id",
        id,
        "--generation",
        "1",
        "--config",
    ];
    assert!(run(h, &args).is_err());
    args[4] = "$(invalid)";
    assert!(run(h, &args).is_err());
    assert_eq!(run(h, &["show", id])?["emitted"], false);
    Ok(())
}
