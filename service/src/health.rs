use super::*;
use serde_json::Value;

pub fn doctor(store: &Store, wait: Duration, service_only: bool) -> Result<()> {
    let end = Instant::now() + wait;
    loop {
        let mut events = Events::new()?;
        if !wait.is_zero() {
            events.watch(&store.root)?;
            events.watch(&store.folder(true))?;
            events.watch(&store.folder(false))?;
        }
        let (mut report, recovering) = snapshot(store)?;
        let remaining = end.saturating_duration_since(Instant::now());
        if recovering && !remaining.is_zero() {
            events.wait(remaining)?;
            continue;
        }
        if service_only {
            // An isolated readiness probe cannot consume someone else's
            // delivery. Keep both the full verdict and all review counts.
            report["scope"] = "service".into();
            report["all_ok"] = report["ok"].clone();
            report["ok"] = report["service_ready"].clone();
        }
        output!("{}", report);
        ensure!(
            report["ok"] == true,
            "review local service and registered waits"
        );
        return Ok(());
    }
}
fn snapshot(store: &Store) -> Result<(Value, bool)> {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let p = Command::new("/bin/launchctl")
        .args(["print", &format!("gui/{uid}/local.agent-wake.listener")])
        .output()?;
    let report = String::from_utf8_lossy(&p.stdout);
    let exe = store.home.join(".local/bin/agent-wake");
    let registered = p.status.success()
        && report
            .lines()
            .any(|v| v.trim() == format!("program = {}", exe.display()));
    let (live, results, quarantine, listener) = {
        let _guard = store.lock("state.lock")?;
        (
            store.jobs(true)?,
            store.jobs(false)?,
            fs::read_dir(store.root.join("quarantine"))?.count(),
            Store::read_json::<Value>(&store.root.join("listener.json")).ok(),
        )
    };
    let mut invalid = 0;
    let mut paused_badges = 0;
    let mut paused_windows = 0;
    let events = Events::new()?;
    for j in &live {
        let paused = j.source.counter_pid().is_some()
            && !j.emitted
            && j.cursor.badge.is_none_or(|b| !b.available);
        if paused && matches!(j.source, Source::WindowBadge(_)) {
            paused_windows += 1;
        } else if paused {
            paused_badges += 1;
        }
        if j.worker == 0
            || paused
            || j.phase == Phase::Starting
            || (j.phase == Phase::Dispatching && j.changed < now() - 950)
            || !report
                .lines()
                .any(|line| line.trim() == format!("pid = {}", j.worker))
            || j.runtime.boot != recovery::boot()?
            || (j.reader.is_some() && !recovery::alive(j, &events))
            || j.until.is_some_and(|t| t <= now())
            || matches!(j.phase, Phase::Retrying | Phase::NeedsHost)
            || dispatch::validate(&store.home, j).is_err()
        {
            invalid += 1;
        }
    }
    let unattended = results
        .iter()
        .filter(|j| j.awaiting_review() && j.changed < now() - 900)
        .count();
    let stalled = results.iter().filter(|j| j.stalled_counter()).count();
    let attention = results
        .iter()
        .filter(|j| j.stalled_counter() || matches!(j.phase, Phase::Failed | Phase::Uncertain))
        .count();
    let launch_ok = live.is_empty()
        || listener.as_ref().is_some_and(|s| {
            s["boot"].as_str() == recovery::boot().ok()
                && s["parent"] == 1
                && s["version"] == env!("CARGO_PKG_VERSION")
                && live.iter().all(|j| s["pid"] == j.worker)
                && s["pid"]
                    .as_u64()
                    .and_then(|p| recovery::birth(p as u32).ok())
                    == s["birth"].as_u64()
        });
    let hooks = [App::Beeper, App::Mail].map(|app| match client::configured(app, &store.home) {
        Ok(true) => "pinned",
        Ok(false) => "disabled",
        Err(_) => "invalid",
    });
    let codex_delivery = codex::delivery(store, None).ok();
    let reports = codex::pending_reports(store)?.len();
    let deferred = codex::queued_reports(store, false)?.len();
    let service_ready = registered
        && launch_ok
        && codex_delivery.is_some()
        && !hooks.contains(&"invalid")
        && invalid + quarantine == 0;
    let ok = service_ready && attention + unattended + reports == 0;
    let recovering = registered
        && !hooks.contains(&"invalid")
        && quarantine == 0
        && !live.iter().any(|j| j.phase == Phase::NeedsHost)
        && (!launch_ok
            || live
                .iter()
                .any(|j| j.worker == 0 || matches!(j.phase, Phase::Starting | Phase::Retrying)));
    let report = serde_json::json!({
        "version":env!("CARGO_PKG_VERSION"), "ok":ok, "service_ready":service_ready,"current_login":launch_ok,
        "restored":live.iter().filter(|j|j.runtime.restored>0).count(),
        "needs_host":live.iter().filter(|j|j.phase==Phase::NeedsHost).count(),
        "mail_readers":live.iter().filter(|j|j.runtime.bridge).count(),
        "unfiltered":live.iter().filter(|j|j.runtime.bridge && j.runtime.unfiltered).count(),
        "registered":registered, "active":live.len(), "degraded":invalid,
        "paused_web_badges":paused_badges,
        "stalled_web_badges":stalled,
        "paused_window_badges":paused_windows,
        "lifecycle":{"beeper":hooks[0], "mail":hooks[1]},
        "attention":attention, "unhandled":unattended, "quarantined":quarantine,
        "codex":dispatch::codex_path(&store.home).is_ok(),
        "codex_delivery":codex_delivery,"codex_results":reports,"codex_deferred_results":deferred,
        "codex_skill":codex::skill_path(&store.home).is_ok(),
        "hermes":hermes::path(&store.home).is_ok(),
        "agy":store.home.join(".local/bin/agy").is_file()
    });
    Ok((report, recovering))
}
