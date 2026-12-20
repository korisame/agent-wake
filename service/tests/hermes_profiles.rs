//! Alternate providers are exercised against a local CLI fixture only.
//! No model invocation, token or preconfigured user profile is needed.
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};
mod support;
use support::{command, first, run};

const CLIENT: &str = r#"#!/bin/sh
set -eu
[ "$1" = --profile ] && [ "$2" = reviewer ] || exit 3
[ "$HERMES_HOME" = "$HOME/.hermes/profiles/reviewer" ] || exit 4
[ "$3" = --safe-mode ] && [ "$4" = --provider ] && [ "$5" = fixture ] || exit 5
[ "$6" = --model ] && [ "$7" = catalog/model:small ] || exit 6
[ "$8" = --toolsets ] && [ "$9" = todo ] || exit 7
shift 9
[ "$1" = --resume ] && [ "$3" = --in ] && [ "$4" = "$HOME" ] || exit 8
[ "$5" = --usage-file ] && [ "$7" = -z ] && [ "$8" = "Agent Wake" ] || exit 9
[ "$#" -eq 8 ] || exit 10
printf 'one\n' >> "$HOME/invocations"
db="$HERMES_HOME/state.db"
sqlite3 "$db" "INSERT INTO messages(session_id,role,content) VALUES('$2','user','Agent Wake');
    INSERT INTO messages(session_id,role,content,finish_reason) VALUES('$2','assistant','ok','stop');"
provider=fixture
if [ -f "$HOME/wrong-provider" ]; then provider=other; fi
if [ -f "$HOME/duplicate" ]; then
    sqlite3 "$db" "INSERT INTO messages(session_id,role,content) VALUES('$2','user','Agent Wake');"
fi
cost=$(sqlite3 "$db" "SELECT cost_status FROM sessions WHERE id='$2'")
printf '{"session_id":"%s","completed":true,"failed":false,"interrupted":false,"partial":false,"model":"catalog/model:small","provider":"%s","cost_status":"%s","api_calls":1}\n' "$2" "$provider" "$cost" > "$6"
"#;

fn seed(h: &Path, id: &str) -> Result<Connection> {
    let root = h.join(".hermes/profiles/reviewer");
    fs::create_dir_all(&root)?;
    fs::create_dir_all(h.join(".local/bin"))?;
    let script = h.join(".local/bin/hermes");
    fs::write(&script, CLIENT)?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
    let db = Connection::open(root.join("state.db"))?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
      CREATE TABLE sessions(id TEXT PRIMARY KEY, model TEXT, source TEXT, archived INTEGER,
        billing_provider TEXT, billing_base_url TEXT,billing_mode TEXT,cost_status TEXT,
        cwd TEXT, started_at REAL, model_config TEXT);
      CREATE TABLE messages(id INTEGER PRIMARY KEY,session_id TEXT,role TEXT,content TEXT,
        finish_reason TEXT,active INTEGER DEFAULT 1);",
    )?;
    db.execute(
        "INSERT INTO sessions VALUES(?1,'catalog/model:small','oneshot',0,'fixture',
        'https://provider.example.invalid/v1','subscription_included','included',?2,123.456,NULL)",
        params![id, h.to_str()],
    )?;
    Ok(db)
}
fn sid() -> String {
    format!("local-{}", "5d".repeat(32))
}

#[test]
fn check_validates_billing_runtime_and_scope_without_invoking_hermes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let h = tmp.path().canonicalize()?;
    let id = sid();
    let db = seed(&h, &id)?;
    let check = &[
        "hermes-check",
        "--session",
        &id,
        "--hermes-profile",
        "reviewer",
    ][..];
    let ok = run(&h, check)?;
    ensure!(ok["ok"] == true && ok["included"] == true && ok["invoked"] == false);
    let rejects = |args: &[&str]| -> Result<()> {
        let out = command(&h, args).output()?;
        ensure!(
            !out.status.success()
                && out.stdout.is_empty()
                && !String::from_utf8_lossy(&out.stderr).contains("provider.example")
        );
        Ok(())
    };
    rejects(&check[..3])?;
    rejects(&[check, &["--hermes-provider", "other"]].concat())?;
    ensure!(!h.join("Library/Application Support/Agent Wake").exists());
    rejects(&[
        "watch",
        "--target",
        "wait",
        "--hermes-profile",
        "reviewer",
        "signal",
        "test",
    ])?;
    symlink(
        h.join(".hermes/profiles/reviewer"),
        h.join(".hermes/profiles/link"),
    )?;
    for profile in ["link", "../reviewer", "Active", "../", "--unsafe"] {
        rejects(&[&check[..4], &[profile]].concat())?;
    }
    for (field, raw) in [
        ("source", "gateway"),
        ("archived", "1"),
        ("billing_provider", "auto"),
        ("billing_provider", "openai-codex"),
        ("billing_base_url", "https://user@x.invalid"),
        ("billing_base_url", "https://test.invalid/?secret"),
        ("model", "--other"),
        ("model", "name\nvalue"),
        ("cwd", "/"),
        (
            "model_config",
            r#"{"gateway_runtime":{"provider":"fixture","fallback_active":true,"base_url":"https://provider.example.invalid/v1"}}"#,
        ),
        (
            "model_config",
            r#"{"gateway_runtime":{"provider":"other","fallback_active":false,"base_url":"https://provider.example.invalid/v1"}}"#,
        ),
    ] {
        db.execute_batch("SAVEPOINT trial;")?;
        let old: rusqlite::types::Value =
            db.query_row(&format!("SELECT {field} FROM sessions"), [], |r| r.get(0))?;
        db.execute(&format!("UPDATE sessions SET {field}=?1"), [raw])?;
        db.execute_batch("RELEASE trial;")?;
        rejects(check)?;
        db.execute(&format!("UPDATE sessions SET {field}=?1"), [old])?;
    }
    db.execute_batch("UPDATE sessions SET cost_status='estimated',billing_mode=NULL;")?;
    rejects(check)?;
    rejects(&[check, &["--hermes-allow-metered"]].concat())?;
    let explicit = [
        check,
        &["--hermes-provider", "fixture", "--hermes-allow-metered"],
    ]
    .concat();
    ensure!(run(&h, &explicit)?["included"] == false);
    ensure!(
        !h.join("invocations").exists()
            && command(&h, &["list", "--all"]).output()?.stdout.is_empty()
    );
    Ok(())
}

#[test]
fn google_ai_ultra_subscription_is_recognized_only_with_expected_endpoint_and_billing() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let h = tmp.path().canonicalize()?;
    let id = sid();
    let db = seed(&h, &id)?;
    let check = &[
        "hermes-check",
        "--session",
        &id,
        "--hermes-profile",
        "reviewer",
        "--hermes-provider",
        "google-ai-ultra",
    ][..];
    db.execute_batch(
        "UPDATE sessions SET billing_provider='google-ai-ultra',
            billing_base_url='https://generativelanguage.googleapis.com/v1beta',
            billing_mode=NULL, cost_status='estimated';",
    )?;
    let ok = run(&h, check)?;
    ensure!(ok["ok"] == true && ok["included"] == true && ok["invoked"] == false);
    db.execute_batch(
        "UPDATE sessions SET billing_mode='subscription_included', cost_status='included';",
    )?;
    let ok_explicit = run(&h, check)?;
    ensure!(ok_explicit["ok"] == true && ok_explicit["included"] == true);
    let rejects = |args: &[&str]| -> Result<()> {
        let out = command(&h, args).output()?;
        ensure!(!out.status.success() && out.stdout.is_empty());
        Ok(())
    };
    for (field, raw) in [
        ("billing_base_url", "https://evil.example.invalid/v1beta"),
        ("billing_mode", "api_key"),
        ("cost_status", "actual"),
        ("cost_status", "unknown"),
    ] {
        db.execute_batch(
            "UPDATE sessions SET billing_base_url='https://generativelanguage.googleapis.com/v1beta',
                billing_mode=NULL, cost_status='estimated';",
        )?;
        db.execute(&format!("UPDATE sessions SET {field}=?1"), [raw])?;
        rejects(check)?;
        rejects(&[check, &["--hermes-allow-metered"]].concat())?;
    }
    ensure!(!h.join("invocations").exists());
    // Default profile must be rejected for google-ai-ultra because --safe-mode disables plugins.
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    let default_root = h.join(".hermes");
    fs::copy(
        h.join(".hermes/profiles/reviewer/state.db"),
        default_root.join("state.db"),
    )?;
    let default_db = Connection::open(default_root.join("state.db"))?;
    default_db.execute_batch(
        "UPDATE sessions SET billing_base_url='https://generativelanguage.googleapis.com/v1beta',
            billing_mode=NULL, cost_status='estimated';",
    )?;
    rejects(&[
        "hermes-check",
        "--session",
        &id,
        "--hermes-provider",
        "google-ai-ultra",
    ])?;
    Ok(())
}

#[test]
fn google_ai_ultra_named_profile_resumes_without_safe_mode() -> Result<()> {
    const GOOGLE_CLIENT: &str = r#"#!/bin/sh
set -eu
[ "$1" = --profile ] && [ "$2" = wake ] || exit 3
[ "$HERMES_HOME" = "$HOME/.hermes/profiles/wake" ] || exit 4
[ "$3" = --provider ] && [ "$4" = google-ai-ultra ] || exit 5
[ "$5" = --model ] && [ "$6" = gemini-helium ] || exit 6
[ "$7" = --toolsets ] && [ "$8" = todo ] || exit 7
shift 8
[ "$1" = --resume ] && [ "$3" = --in ] && [ "$4" = "$HOME" ] || exit 8
[ "$5" = --usage-file ] && [ "$7" = -z ] && [ "$8" = "Agent Wake" ] || exit 9
[ "$#" -eq 8 ] || exit 10
printf 'one\n' >> "$HOME/invocations"
db="$HERMES_HOME/state.db"
sqlite3 "$db" "INSERT INTO messages(session_id,role,content) VALUES('$2','user','Agent Wake');
    INSERT INTO messages(session_id,role,content,finish_reason) VALUES('$2','assistant','ok','stop');"
printf '{"session_id":"%s","completed":true,"failed":false,"interrupted":false,"partial":false,"model":"gemini-helium","provider":"google-ai-ultra","cost_status":"estimated","api_calls":1}\n' "$2" > "$6"
"#;
    let tmp = tempfile::tempdir()?;
    let h = tmp.path().canonicalize()?;
    let id = sid();
    let root = h.join(".hermes/profiles/wake");
    fs::create_dir_all(&root)?;
    fs::create_dir_all(h.join(".local/bin"))?;
    let script = h.join(".local/bin/hermes");
    fs::write(&script, GOOGLE_CLIENT)?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
    let db = Connection::open(root.join("state.db"))?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
      CREATE TABLE sessions(id TEXT PRIMARY KEY, model TEXT, source TEXT, archived INTEGER,
        billing_provider TEXT, billing_base_url TEXT, billing_mode TEXT, cost_status TEXT,
        cwd TEXT, started_at REAL, model_config TEXT);
      CREATE TABLE messages(id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT,
        finish_reason TEXT, active INTEGER DEFAULT 1);",
    )?;
    db.execute(
        "INSERT INTO sessions VALUES(?1,'gemini-helium','oneshot',0,'google-ai-ultra',
        'https://generativelanguage.googleapis.com/v1beta',NULL,'estimated',?2,123.456,NULL)",
        params![id, h.to_str()],
    )?;
    let (_svc, _anchor) = first(&h, &["watch", "--target", "wait", "signal", "anchor"])?;
    let arm = run(
        &h,
        &[
            "watch",
            "--target",
            "hermes",
            "--session",
            &id,
            "--hermes-profile",
            "wake",
            "--hermes-provider",
            "google-ai-ultra",
            "signal",
            "probe",
        ],
    )?;
    ensure!(arm["state"] == "armed");
    let watch = arm["id"].as_str().unwrap();
    run(&h, &["emit", watch, "--generation", "1"])?;
    let output = command(
        &h,
        &["await", watch, "--generation", "1", "--timeout", "10"],
    )
    .output()?;
    let r: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    ensure!(r["state"] == "resumed", "got: {}", r);
    ensure!(output.status.success());
    ensure!(fs::read_to_string(h.join("invocations"))?.lines().count() == 1);
    Ok(())
}

#[test]
fn alternate_profile_rearm_and_delivery_are_bound_to_the_same_session() -> Result<()> {
    for mode in ["included", "other", "changed", "duplicate", "metered"] {
        let tmp = tempfile::tempdir()?;
        let h = tmp.path().canonicalize()?;
        let id = sid();
        let db = seed(&h, &id)?;
        let mut args = vec![
            "watch",
            "--target",
            "hermes",
            "--session",
            &id,
            "--hermes-profile",
            "reviewer",
            "--hermes-provider",
            "fixture",
        ];
        if mode == "metered" {
            db.execute_batch("UPDATE sessions SET cost_status='estimated',billing_mode=NULL;")?;
            args.push("--hermes-allow-metered");
        }
        args.extend(["signal", "probe"]);
        let (_svc, _anchor) = first(&h, &["watch", "--target", "wait", "signal", "anchor"])?;
        let arm = run(&h, &args)?;
        ensure!(arm["state"] == "armed" && arm == run(&h, &args)?);
        let watch = arm["id"].as_str().unwrap();
        let saved = run(&h, &["show", watch])?.to_string();
        ensure!(!saved.contains("provider.example") && !saved.contains("catalog/model:small"));
        if mode == "changed" {
            db.execute_batch("UPDATE sessions SET model='changed'")?;
        }
        if mode == "other" {
            fs::write(h.join("wrong-provider"), "")?;
        }
        if mode == "duplicate" {
            fs::write(h.join("duplicate"), "")?;
        }
        let expected = match mode {
            "changed" => "needs_host",
            "other" | "duplicate" => "uncertain",
            _ => "resumed",
        };
        let rounds = if mode == "included" { 2 } else { 1 };
        for n in 1..=rounds {
            let generation = n.to_string();
            let emit = &["emit", watch, "--generation", &generation];
            run(&h, emit)?;
            let _ = command(&h, emit).output()?;
            let output = command(
                &h,
                &[
                    "await",
                    watch,
                    "--generation",
                    &generation,
                    "--timeout",
                    "10",
                ],
            )
            .output()?;
            let r: serde_json::Value = serde_json::from_slice(&output.stdout)?;
            ensure!(r["state"] == expected, "{mode}: {}", r["state"]);
            ensure!(output.status.success() == (expected == "resumed"));
            if n < rounds {
                run(&h, &["rearm", watch, "--generation", &generation])?;
            }
        }
        if mode == "changed" {
            ensure!(!h.join("invocations").exists());
        } else {
            ensure!(fs::read_to_string(h.join("invocations"))?.lines().count() == rounds);
        }
    }
    Ok(())
}
