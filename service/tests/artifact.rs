//! Exercise candidate stability in the shared listener and a protected-folder
//! host observer. The fixture never opens a real Downloads directory.
mod support;
use anyhow::{Context, Result};
use std::fs;
use std::time::{Duration, Instant};
use support::{run, start};

fn check_candidate(protected: bool) -> Result<()> {
    let d = tempfile::tempdir()?;
    let root = d.path().canonicalize()?;
    let h = root.as_path();
    let folder = h.join(if protected { "Downloads" } else { "build" });
    fs::create_dir(&folder)?;
    let path = folder.join("archive name.bin");
    let file = path.to_str().context("test file")?;
    fs::write(&path, "old!")?;
    let (listener, anchor) = support::first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let options = [
        "watch",
        "--target",
        "wait",
        "artifact",
        file,
        "--quiet-ms",
        "200",
        "--bytes",
        "4",
    ];
    let job = run(h, &options)?;
    assert_eq!(job["state"], "armed");
    assert_eq!(job["reader"].is_number(), protected);
    let id = job["id"].as_str().unwrap();
    assert_eq!(run(h, &options)?["id"], id);
    let pending = h
        .join("Library/Application Support/Agent Wake/pending")
        .join(id);
    // Any incorrect early delivery would replace or remove the pending inode.
    let mut ev = agent_wake::events::Events::new()?;
    ev.watch(&pending)?;
    assert!(!ev.wait(Duration::from_millis(260))?);
    fs::write(&path, b"")?;
    fs::write(&path, b"ab")?;
    assert!(!ev.wait(Duration::from_millis(260))?);
    fs::remove_file(&path)?;
    assert!(!ev.wait(Duration::from_millis(260))?);

    let staging = folder.join(".part");
    fs::write(&staging, "abcd")?;
    let before = Instant::now();
    fs::rename(&staging, &path)?;
    let status = run(h, &["await", id, "--generation", "1", "--timeout", "4"])?;
    assert_eq!(status["state"], "matched");
    assert!(before.elapsed() >= Duration::from_millis(195));
    assert_eq!(
        run(h, &["rearm", id, "--generation", "1"])?["state"],
        "armed"
    );
    assert!(run(h, &["await", id, "--generation", "2", "--timeout", "0"]).is_err());
    // During a service restart the file can be replaced without a live
    // notification. Replay from the original durable fingerprint.
    drop(listener);
    fs::write(&staging, "efgh")?;
    fs::rename(staging, &path)?;
    let _restarted = start(h)?;
    let result = run(h, &["await", id, "--generation", "2", "--timeout", "5"])?;
    assert_eq!(result["state"], "matched");
    assert_eq!(result["generation"], 2);
    run(h, &["finish", id, "--generation", "2"])?;
    let now = run(
        h,
        &[
            "watch",
            "--target",
            "wait",
            "artifact",
            file,
            "--existing",
            "--quiet-ms",
            "100",
        ],
    )?;
    let current = now["id"].as_str().unwrap();
    assert_eq!(
        run(h, &["await", current, "--timeout", "4"])?["state"],
        "matched"
    );
    run(h, &["finish", current, "--generation", "1"])?;
    let link = folder.join("alias");
    std::os::unix::fs::symlink(&path, &link)?;
    for invalid in [
        vec![link.to_str().unwrap()],
        vec![file, "--quiet-ms", "0"],
        vec![file, "--bytes", "0"],
    ] {
        let mut args = vec!["watch", "--target", "wait", "artifact"];
        args.extend(invalid);
        assert!(run(h, &args).is_err());
    }
    run(
        h,
        &[
            "cancel",
            anchor["id"].as_str().unwrap(),
            "--generation",
            "1",
        ],
    )?;
    assert!(!pending.exists());
    Ok(())
}

#[test]
fn shared_listener_waits_for_stable_output() -> Result<()> {
    check_candidate(false)
}

#[test]
fn host_observer_waits_for_stable_output() -> Result<()> {
    check_candidate(true)
}

#[test]
fn digest_blocks_same_size_corruption_and_finishes_once() -> Result<()> {
    use sha2::{Digest, Sha256};
    let d = tempfile::tempdir()?;
    let h = d.path();
    let (_service, anchor) = support::first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let path = h.join("archive");
    let file = path.to_str().unwrap();
    let content = vec![45_u8; 600_001];
    let digest = hex::encode_upper(Sha256::digest(&content));
    for invalid in ["short", &"x".repeat(64)] {
        assert!(
            run(
                h,
                &[
                    "watch", "--target", "wait", "artifact", file, "--sha256", invalid
                ]
            )
            .is_err()
        );
    }
    let registered = run(
        h,
        &[
            "watch",
            "--target",
            "wait",
            "--stop-after",
            "1",
            "artifact",
            file,
            "--quiet-ms",
            "90",
            "--bytes",
            "600001",
            "--sha256",
            &digest,
        ],
    )?;
    assert_eq!(registered["last_generation"], true);
    let id = registered["id"].as_str().unwrap();
    let pending = h
        .join("Library/Application Support/Agent Wake/pending")
        .join(id);
    let mut ev = agent_wake::events::Events::new()?;
    ev.watch(&pending)?;
    fs::write(&path, vec![42_u8; 600_001])?;
    assert!(!ev.wait(Duration::from_millis(330))?);
    assert!(
        run(
            h,
            &[
                "await",
                id,
                "--generation",
                "1",
                "--finish",
                "--timeout",
                "0"
            ]
        )
        .is_err()
    );
    assert_eq!(run(h, &["show", id])?["phase"], "armed");
    fs::write(h.join("temporary"), content)?;
    fs::rename(h.join("temporary"), &path)?;
    let result = run(
        h,
        &[
            "await",
            id,
            "--generation",
            "1",
            "--finish",
            "--timeout",
            "5",
        ],
    )?;
    assert_eq!(result["state"], "matched");
    assert_eq!(result["finished"], true);
    fs::write(&path, b"later")?;
    assert!(run(h, &["show", id]).is_err());
    assert!(!pending.exists());
    assert_eq!(
        run(h, &["stop", id, "--generation", "1"])?["state"],
        "absent"
    );
    assert_eq!(
        run(
            h,
            &["stop", anchor["id"].as_str().unwrap(), "--generation", "1"]
        )?["state"],
        "stopped"
    );
    Ok(())
}

#[test]
fn digest_rejects_replaced_files_links_and_cancellation_during_read() -> Result<()> {
    use agent_wake::sources::Source;
    use sha2::{Digest, Sha256};
    let d = tempfile::tempdir()?;
    let h = d.path();
    let path = h.join("artifact");
    let bytes = vec![42_u8; 600_001];
    fs::write(&path, &bytes)?;
    let src = Source::Artifact {
        path: path.clone(),
        quiet_ms: 75,
        bytes: None,
        sha256: Some(hex::encode(Sha256::digest(&bytes))),
        existing: false,
    };
    let original = src.snapshot(h, None)?;
    assert!(!src.verify_digest(&original, || Ok(true))?);
    let mut reads = 0;
    assert!(!src.verify_digest(&original, || {
        reads += 1;
        if reads == 2 {
            fs::write(h.join("copy"), &bytes)?;
            fs::rename(h.join("copy"), &path)?;
        }
        Ok(false)
    })?);
    let current = src.snapshot(h, None)?;
    assert!(src.verify_digest(&current, || Ok(false))?);
    // Truncating or deleting the file mid-hash returns false rather than erroring.
    let mut trunc_reads = 0;
    assert!(!src.verify_digest(&current, || {
        trunc_reads += 1;
        if trunc_reads == 2 {
            fs::write(&path, b"short")?;
        }
        Ok(false)
    })?);
    fs::write(&path, &bytes)?;
    let current = src.snapshot(h, None)?;
    fs::remove_file(&path)?;
    assert!(!src.verify_digest(&current, || Ok(false))?);
    fs::write(&path, &bytes)?;
    let current = src.snapshot(h, None)?;
    fs::rename(&path, h.join("other"))?;
    std::os::unix::fs::symlink(h.join("other"), &path)?;
    assert!(src.verify_digest(&current, || Ok(false)).is_err());
    Ok(())
}

#[test]
fn stop_is_generation_bound_and_does_not_close_a_replacement() -> Result<()> {
    let d = tempfile::tempdir()?;
    let h = d.path();
    let (_service, anchor) = support::first(h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let job = run(h, &["watch", "--target", "wait", "signal", "build"])?;
    let id = job["id"].as_str().unwrap();
    for n in ["0", "-1", "4294967296"] {
        assert!(
            run(
                h,
                &[
                    "watch",
                    "--target",
                    "wait",
                    "--stop-after",
                    n,
                    "signal",
                    "other"
                ]
            )
            .is_err()
        );
    }
    // Counts above one require a source with distinct events. An ordinary
    // file can change several times during the same write.
    assert!(
        run(
            h,
            &[
                "watch",
                "--target",
                "wait",
                "--stop-after",
                "2",
                "file",
                "other"
            ]
        )
        .is_err()
    );
    assert!(
        run(
            h,
            &[
                "watch",
                "--target",
                "wait",
                "--stop-after",
                "1",
                "signal",
                "build"
            ]
        )
        .is_err()
    );
    assert!(run(h, &["stop", id]).is_err());
    run(h, &["emit", id, "--generation", "1", "--ending", "failed"])?;
    assert!(
        run(
            h,
            &[
                "await",
                id,
                "--generation",
                "1",
                "--finish",
                "--timeout",
                "0"
            ]
        )
        .is_err()
    );
    assert_eq!(run(h, &["show", id])?["cursor"]["ending"], "failed");
    let fresh = run(h, &["rearm", id, "--generation", "1"])?;
    assert_eq!(fresh["generation"], 2);
    assert!(run(h, &["stop", id, "--generation", "1"]).is_err());
    assert!(
        run(
            h,
            &[
                "await",
                id,
                "--generation",
                "1",
                "--finish",
                "--timeout",
                "0"
            ]
        )
        .is_err()
    );
    assert_eq!(run(h, &["show", id])?["generation"], 2);
    assert_eq!(
        run(h, &["stop", id, "--generation", "2"])?["state"],
        "stopped"
    );
    assert!(run(h, &["emit", id, "--generation", "2"]).is_err());
    let next = run(
        h,
        &[
            "watch",
            "--target",
            "wait",
            "--stop-after",
            "1",
            "signal",
            "build",
        ],
    )?;
    let nid = next["id"].as_str().unwrap();
    assert_ne!(id, nid);
    assert_eq!(
        run(h, &["stop", id, "--generation", "2"])?["state"],
        "absent"
    );
    run(
        h,
        &["emit", nid, "--generation", "1", "--ending", "completed"],
    )?;
    assert!(run(h, &["rearm", nid]).is_err());
    assert_eq!(
        run(h, &["rearm", nid, "--generation", "1"])?["state"],
        "finished"
    );
    assert!(run(h, &["show", nid]).is_err());
    assert!(run(h, &["emit", nid, "--generation", "1"]).is_err());
    run(
        h,
        &["stop", anchor["id"].as_str().unwrap(), "--generation", "1"],
    )?;
    Ok(())
}
