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
            events.watch(&codex::outbox(store))?;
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
fn should_wait_recovery(
    healthy_prereqs: bool,
    launch_ok: bool,
    live: &[Job],
    mut reader_alive: impl FnMut(&Job) -> bool,
) -> bool {
    healthy_prereqs
        && (!launch_ok
            || live.iter().any(|j| {
                j.phase != Phase::NeedsHost
                    && (j.worker == 0
                        || matches!(j.phase, Phase::Starting | Phase::Retrying)
                        || (j.reader.is_some() && !reader_alive(j)))
            }))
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
    let mut waiting_for_inbox = 0;
    let mut paused_windows = 0;
    let events = Events::new()?;
    for j in &live {
        let waiting = j.phase == Phase::Armed
            && !j.emitted
            && j.cursor.badge.is_some_and(|b| b.waiting_for_inbox())
            && j.reader.is_some();
        if waiting {
            waiting_for_inbox += 1;
        }
        let paused = !waiting
            && j.source.counter_pid().is_some()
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
        .filter(|j| {
            j.stalled_counter()
                || j.interrupted_counter()
                || matches!(j.phase, Phase::Failed | Phase::Uncertain)
        })
        .count();
    let hooks = [App::Beeper, App::Mail].map(|app| match client::configured(app, &store.home) {
        Ok(true) => "pinned",
        Ok(false) => "disabled",
        Err(_) => "invalid",
    });
    let codex_delivery = codex::delivery(store, None).ok();
    let reports = codex::pending_reports(store).ok().map(|v| v.len());
    let deferred = codex::queued_reports(store, false).ok().map(|v| v.len());
    let launch_ok = (live.is_empty() && deferred == Some(0))
        || listener.as_ref().is_some_and(|s| {
            s["boot"].as_str() == recovery::boot().ok()
                && s["parent"] == 1
                && s["version"] == env!("CARGO_PKG_VERSION")
                && live.iter().all(|j| s["pid"] == j.worker)
                && s["pid"]
                    .as_u64()
                    .and_then(|p| u32::try_from(p).ok())
                    .is_some_and(|p| {
                        recovery::birth(p).ok() == s["birth"].as_u64()
                            && report
                                .lines()
                                .any(|line| line.trim() == format!("pid = {p}"))
                    })
        });
    let service_ready = registered
        && launch_ok
        && codex_delivery.is_some()
        && reports.is_some()
        && deferred.is_some()
        && !hooks.contains(&"invalid")
        && invalid + quarantine == 0;
    let ok = service_ready && attention + unattended + reports.unwrap_or(1) == 0;
    let healthy_prereqs = registered
        && !hooks.contains(&"invalid")
        && quarantine == 0
        && codex_delivery.is_some()
        && reports.is_some()
        && deferred.is_some();
    let recovering = should_wait_recovery(healthy_prereqs, launch_ok, &live, |j| {
        recovery::alive(j, &events)
    });
    let report = serde_json::json!({
        "version":env!("CARGO_PKG_VERSION"), "ok":ok, "service_ready":service_ready,"current_login":launch_ok,
        "restored":live.iter().filter(|j|j.runtime.restored>0).count(),
        "needs_host":live.iter().filter(|j|j.phase==Phase::NeedsHost).count(),
        "mail_readers":live.iter().filter(|j|j.runtime.bridge).count(),
        "unfiltered":live.iter().filter(|j|j.runtime.bridge && j.runtime.unfiltered).count(),
        "registered":registered, "active":live.len(), "degraded":invalid,
        "paused_web_badges":paused_badges,
        "waiting_for_inbox":waiting_for_inbox,
        "stalled_web_badges":stalled,
        "paused_window_badges":paused_windows,
        "lifecycle":{"beeper":hooks[0], "mail":hooks[1]},
        "attention":attention, "unhandled":unattended, "quarantined":quarantine,
        "codex":dispatch::codex_path(&store.home).is_ok(),
        "codex_delivery":codex_delivery,"codex_results":reports,"codex_deferred_results":deferred,
        "codex_skill":codex::skill_path(&store.home).is_ok(),
        "hermes":hermes::path(&store.home).is_ok(),
        "agy":store.home.join(".local/bin/agy").is_file(),
        "agy_app":agy_app::available(&store.home)
    });
    Ok((report, recovering))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn deferred_outbox_requires_live_listener_and_damaged_files_report_json() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::new(tmp.path().canonicalize()?)?;

        // Empty pending and empty outbox: idle listener is allowed.
        let (idle, _) = snapshot(&store)?;
        assert_eq!(idle["current_login"], true);
        assert_eq!(idle["codex_deferred_results"], 0);
        assert_eq!(idle["codex_results"], 0);

        // A valid queued report with no running listener must mark current_login false.
        let id = Uuid::new_v4().to_string();
        let session = Uuid::new_v4().to_string();
        let ticket = {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(format!("agent-wake/v1/{session}/{id}/1"));
            let mut bytes = [0u8; 16];
            bytes.copy_from_slice(&digest[..16]);
            uuid::Builder::from_custom_bytes(bytes)
                .into_uuid()
                .to_string()
        };
        let queued = codex::outbox(&store).join(&ticket);
        fs::write(
            &queued,
            serde_json::to_vec(&serde_json::json!({
                "session": session,
                "id": id,
                "generation": 1,
                "answer": "ready"
            }))?,
        )?;
        fs::set_permissions(&queued, fs::Permissions::from_mode(0o600))?;
        let (pending_report, _) = snapshot(&store)?;
        assert_eq!(pending_report["codex_deferred_results"], 1);
        assert_eq!(pending_report["current_login"], false);
        assert_eq!(pending_report["service_ready"], false);
        assert_eq!(pending_report["ok"], false);

        // Damaged outbox or result files degrade health JSON instead of crashing doctor.
        fs::write(codex::outbox(&store).join("damaged"), b"not-json")?;
        let (bad_outbox, recovering) = snapshot(&store)?;
        assert!(bad_outbox["codex_deferred_results"].is_null());
        assert_eq!(bad_outbox["service_ready"], false);
        assert_eq!(bad_outbox["ok"], false);
        assert!(!recovering);

        fs::remove_file(codex::outbox(&store).join("damaged"))?;
        fs::remove_file(&queued)?;
        fs::write(store.root.join("codex-result-not-a-uuid.json"), b"{}")?;
        let (bad_result, recovering) = snapshot(&store)?;
        assert!(bad_result["codex_results"].is_null());
        assert_eq!(bad_result["service_ready"], false);
        assert_eq!(bad_result["ok"], false);
        assert!(!recovering);

        // Non-empty pending with an orphaned/non-launchd listener.json (or
        // overflowing 64-bit PID) must not falsely report current_login true.
        fs::remove_file(store.root.join("codex-result-not-a-uuid.json"))?;
        let pid = std::process::id();
        let birth = recovery::birth(pid)?;
        let boot = recovery::boot()?;
        let watch_id = Uuid::new_v4().to_string();
        let watch = serde_json::json!({
            "id": watch_id,
            "session": "",
            "target": "wait",
            "cwd": store.home,
            "source": {"kind": "signal", "name": "health-check"},
            "cursor": {"position": 0, "binding": "", "stamp": "", "last": null},
            "since": 0,
            "until": null,
            "phase": "armed",
            "emitted": false,
            "generation": 1,
            "worker": pid,
            "changed": now(),
            "attempts": 0,
            "retry": 0,
            "fault": null,
            "reader": null,
            "runtime": {"boot": boot}
        });
        let pending_file = store.path(&watch_id, true);
        fs::write(&pending_file, serde_json::to_vec(&watch)?)?;
        fs::set_permissions(&pending_file, fs::Permissions::from_mode(0o600))?;
        for fake_pid in [u64::from(pid), (1u64 << 32) + u64::from(pid)] {
            let listener_file = store.root.join("listener.json");
            fs::write(
                &listener_file,
                serde_json::to_vec(&serde_json::json!({
                    "boot": boot,
                    "pid": fake_pid,
                    "started": now(),
                    "birth": birth,
                    "parent": 1,
                    "version": env!("CARGO_PKG_VERSION")
                }))?,
            )?;
            fs::set_permissions(&listener_file, fs::Permissions::from_mode(0o600))?;
            let (orphan, _) = snapshot(&store)?;
            assert_eq!(orphan["current_login"], false);
            assert_eq!(orphan["service_ready"], false);
        }
        Ok(())
    }

    #[test]
    fn needs_host_does_not_block_recovery_wait_or_stall_once_settled() {
        let make = |phase: Phase, worker: u32| Job {
            id: Uuid::new_v4().to_string(),
            session: String::new(),
            target: Target::Wait,
            codex_idle_only: false,
            agy_model: None,
            hermes: None,
            cwd: PathBuf::from("/"),
            source: Source::Signal {
                name: "health-test".into(),
            },
            cursor: Cursor::default(),
            delivery: None,
            stop_after: None,
            since: 0,
            until: None,
            lifetime: None,
            phase,
            emitted: false,
            generation: 1,
            worker,
            changed: 0,
            attempts: 0,
            retry: 0,
            fault: None,
            reader: None,
            case: None,
            runtime: Default::default(),
        };

        let needs_host_adopted = make(Phase::NeedsHost, 42);
        let armed = make(Phase::Armed, 42);
        let starting = make(Phase::Starting, 42);
        let retrying = make(Phase::Retrying, 42);
        let unassigned = make(Phase::Armed, 0);

        // Pre-existing NeedsHost watches must not prevent doctor --wait from
        // waiting while !launch_ok after startup or upgrade-live.
        assert!(should_wait_recovery(
            true,
            false,
            std::slice::from_ref(&needs_host_adopted),
            |_| true,
        ));
        assert!(should_wait_recovery(
            true,
            false,
            &[needs_host_adopted.clone(), armed.clone()],
            |_| true,
        ));

        // Once launch_ok is true and all non-NeedsHost watches have settled,
        // stop waiting immediately even when NeedsHost watches remain.
        assert!(!should_wait_recovery(
            true,
            true,
            std::slice::from_ref(&needs_host_adopted),
            |_| true,
        ));
        assert!(!should_wait_recovery(
            true,
            true,
            &[needs_host_adopted.clone(), armed.clone()],
            |_| true,
        ));

        // Active non-NeedsHost watches still settling (or waiting for a dead
        // reader to be respawned) must keep waiting even alongside NeedsHost watches.
        assert!(should_wait_recovery(
            true,
            true,
            &[needs_host_adopted.clone(), starting],
            |_| true,
        ));
        assert!(should_wait_recovery(
            true,
            true,
            &[needs_host_adopted.clone(), retrying],
            |_| true,
        ));
        assert!(should_wait_recovery(
            true,
            true,
            &[needs_host_adopted.clone(), unassigned],
            |_| true,
        ));
        let mut dead_reader = make(Phase::Armed, 42);
        dead_reader.reader = Some(999);
        assert!(should_wait_recovery(
            true,
            true,
            &[needs_host_adopted.clone(), dead_reader.clone()],
            |_| false,
        ));
        assert!(!should_wait_recovery(
            true,
            true,
            &[needs_host_adopted.clone(), dead_reader],
            |_| true,
        ));

        // A NeedsHost watch itself does not keep waiting via the per-job check
        // once launch_ok is true, and invalid prereqs never wait.
        let mut needs_host_zero = make(Phase::NeedsHost, 0);
        needs_host_zero.reader = Some(999);
        assert!(!should_wait_recovery(
            true,
            true,
            &[needs_host_zero],
            |_| false,
        ));
        assert!(!should_wait_recovery(
            false,
            false,
            &[needs_host_adopted, armed],
            |_| true,
        ));
    }
}
