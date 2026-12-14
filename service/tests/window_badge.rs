//! Opt-in live test against a public app title on a Mac with Accessibility.
//! Never sends a message or opens an application. Use a disposable window.
use anyhow::{Context, Result, ensure};
use support::{command, first, run};
mod support;

#[test]
#[ignore = "requires a public window that can receive a new item"]
fn native_title_increase_and_one_shot_close() -> Result<()> {
    let pid = std::env::var("AGENT_WAKE_WINDOW_PID")?;
    let label = std::env::var("AGENT_WAKE_WINDOW_LABEL")?;
    let temp = tempfile::tempdir()?;
    let h = temp.path();
    let selector = &["window-badge", "--pid", &pid, "--label", &label][..];
    let args = [
        &["watch", "--target", "wait", "--stop-after", "1"][..],
        selector,
    ]
    .concat();
    let (_worker, anchor) = first(h, &["watch", "--target", "wait", "signal", "test-only"])?;
    let arm = run(h, &args)?;
    let id = arm["id"].as_str().context("missing id")?;
    ensure!(arm["state"] == "armed" && run(h, &args)?["id"] == id);
    let initial = run(h, &["show", id])?;
    ensure!(!initial.to_string().contains(&label));
    let before = initial["cursor"]["badge"]["count"]
        .as_u64()
        .context("no counter")?;
    eprintln!("Window bound, ready for one increase.");
    let result = run(h, &["await", id, "--generation", "1", "--timeout", "150"])?;
    ensure!(result["state"] == "matched");
    let matched = run(h, &["show", id])?;
    let badge = &matched["cursor"]["badge"];
    ensure!(badge["previous"] == before && badge["count"].as_u64().is_some_and(|n| n > before));
    ensure!(!matched.to_string().contains(&label));
    run(h, &["rearm", id, "--generation", "1"])?;
    ensure!(!command(h, &["show", id]).output()?.status.success());
    run(
        h,
        &["stop", anchor["id"].as_str().unwrap(), "--generation", "1"],
    )?;
    Ok(())
}
