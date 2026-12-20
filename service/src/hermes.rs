//! Opt-in, text-only Hermes oneshot delivery. Hermes -z can otherwise
//! auto-approve tools. Keep this route to a single pinned local session,
//! suppress customizations and narrow the toolset to the private task list.
//! The caller owns rearm/finish. An exit code alone is never a receipt.
use super::*;
use rusqlite::{Connection, params};
use serde_json::Value;
use std::process::Stdio;

use agent_wake::turn::Ending;

fn trigger(ending: Option<Ending>) -> &'static str {
    match ending {
        Some(Ending::Failed) => "Agent Wake [failed]",
        Some(Ending::Interrupted) => "Agent Wake [interrupted]",
        _ => "Agent Wake",
    }
}
/// `google-ai-ultra` is provided by Hermes's `google` plugin, which `--safe-mode`
/// skips. Only omit `--safe-mode` on a dedicated non-default profile while keeping
/// `--toolsets todo`, session/workspace pinning, and receipt verification.
fn needs_safe_mode(provider: &str, profile: &str) -> bool {
    !(provider == "google-ai-ultra" && profile != "default")
}
mod binding;
pub use agent_wake::turn::hermes_id as identity;
use binding::session;
pub(crate) use binding::{Binding, Options};
pub fn path(home: &Path) -> Result<PathBuf> {
    let path = home.join(".local/bin/hermes");
    ensure!(path.is_file(), "Hermes CLI required");
    Ok(path)
}

pub fn validate(home: &Path, job: &Job) -> Result<()> {
    path(home)?;
    session(home, job)?;
    Ok(())
}
fn confirmed(v: &Value, id: &str, provider: &str, model: &str, cost: &str) -> bool {
    v["session_id"] == id
        && v["completed"] == true
        && v["failed"] == false
        && v["interrupted"] == false
        && v["partial"] == false
        && v["model"] == model
        && v["provider"] == provider
        && v["cost_status"] == cost
        && v["api_calls"].as_u64().is_some_and(|n| n > 0)
}
pub(super) fn send(home: &Path, job: &Job) -> Result<dispatch::Outcome> {
    send_with(home, job, listener::stopping)
}

fn send_with(
    home: &Path,
    job: &Job,
    mut stopping: impl FnMut() -> bool,
) -> Result<dispatch::Outcome> {
    use dispatch::Outcome::{Defer, State};
    if stopping() {
        return Ok(Defer);
    }
    let pre_spawn = |stopping: &mut dyn FnMut() -> bool| {
        if stopping() {
            Defer
        } else {
            State(Phase::NeedsHost)
        }
    };
    let message = trigger(job.cursor.ending);
    let Ok(binding::Route {
        db,
        model,
        provider,
        cost,
        included: _,
        pin,
    }) = session(home, job)
    else {
        return Ok(pre_spawn(&mut stopping));
    };
    let Ok(start): std::result::Result<i64, _> =
        db.query_row("SELECT COALESCE(MAX(id),0) FROM messages", [], |r| r.get(0))
    else {
        return Ok(pre_spawn(&mut stopping));
    };
    drop(db);
    let Ok(temp) = tempfile::Builder::new()
        .prefix("agent-wake-hermes-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
    else {
        return Ok(pre_spawn(&mut stopping));
    };
    let receipt = temp.path().join("usage.json");
    let (Ok(watchdog), Ok(hermes_home), Ok(hermes_cli)) =
        (deadline::path(), pin.directory(home), path(home))
    else {
        return Ok(pre_spawn(&mut stopping));
    };
    if stopping() {
        return Ok(Defer);
    }
    let mut launch_args = vec!["--profile", pin.profile()];
    if needs_safe_mode(&provider, pin.profile()) {
        launch_args.push("--safe-mode");
    }
    launch_args.extend([
        "--provider",
        &provider,
        "--model",
        &model,
        "--toolsets",
        "todo",
        "--resume",
        &job.session,
        "--in",
    ]);
    let Ok(mut child) = Command::new(watchdog)
        .current_dir(&job.cwd)
        .env_clear()
        .envs(
            [
                "HOME", "PATH", "USER", "LOGNAME", "TMPDIR", "LANG", "LC_ALL",
            ]
            .iter()
            .filter_map(|&key| std::env::var_os(key).map(|v| (key, v))),
        )
        .env("HOME", home)
        .env("HERMES_HOME", hermes_home)
        .args(["-k", "10", "900"])
        .arg(hermes_cli)
        .args(launch_args)
        .arg(&job.cwd)
        .arg("--usage-file")
        .arg(&receipt)
        .args(["-z", message])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Ok(pre_spawn(&mut stopping));
    };
    let status = child.wait()?;
    if !status.success() {
        return Ok(State(Phase::Uncertain));
    }
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(receipt)?;
    let m = f.metadata()?;
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.len() <= 65536
            && m.uid() == temp.path().metadata()?.uid(),
        "invalid usage receipt"
    );
    let v: Value = serde_json::from_reader(std::io::Read::take(f, 65537))?;
    if !confirmed(&v, &job.session, &provider, &model, &cost) {
        return Ok(State(Phase::Uncertain));
    }
    let again = session(home, job)?;
    // Verify that exactly one new user event and one completed reply actually
    // persisted, in that order. Never read or store the reply's content.
    let matched:bool=again.db.query_row(
        "SELECT count(*) FILTER (WHERE role='user')=1
           AND count(*) FILTER (WHERE role='assistant' AND finish_reason='stop' AND length(content)>0)=1
           AND max(id) FILTER (WHERE role='user' AND content=?3)
             < max(id) FILTER (WHERE role='assistant' AND finish_reason='stop')
         FROM messages NOT INDEXED WHERE id>?1 AND session_id=?2 AND active=1",
        params![start,job.session,message],|r|r.get::<_,Option<bool>>(0))?.unwrap_or(false);
    Ok(State(if matched && pin == again.pin {
        Phase::Resumed
    } else {
        Phase::Uncertain
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_and_failed_turns_have_distinct_triggers() {
        assert_eq!(trigger(None), "Agent Wake");
        assert_eq!(trigger(Some(Ending::Completed)), "Agent Wake");
        assert_eq!(
            trigger(Some(Ending::Interrupted)),
            "Agent Wake [interrupted]"
        );
        assert_eq!(trigger(Some(Ending::Failed)), "Agent Wake [failed]");
    }
    #[test]
    fn safe_mode_omitted_only_for_google_ai_ultra_on_named_profile() {
        assert!(needs_safe_mode("openai-codex", "default"));
        assert!(needs_safe_mode("openai-codex", "wake"));
        assert!(needs_safe_mode("fixture", "reviewer"));
        assert!(needs_safe_mode("google-ai-ultra", "default"));
        assert!(!needs_safe_mode("google-ai-ultra", "wake"));
    }
    #[test]
    fn exact_id_and_subscription_completion_required() {
        let sid = format!("local-{}", "ab".repeat(32));
        assert!(identity(&sid).is_ok());
        for id in [
            "latest",
            "title",
            "local-",
            "local-../../path",
            &format!("{sid}a"),
        ] {
            assert!(identity(id).is_err());
        }
        let receipt = serde_json::json!({"session_id":sid,"completed":true,"failed":false,
            "interrupted":false,"partial":false,"model":"gpt-test","provider":"openai-codex",
            "cost_status":"included","api_calls":1});
        let verify = |v: &Value| confirmed(v, &sid, "openai-codex", "gpt-test", "included");
        assert!(verify(&receipt));
        for key in [
            "session_id",
            "completed",
            "failed",
            "interrupted",
            "partial",
            "model",
            "provider",
            "cost_status",
            "api_calls",
        ] {
            let mut bad = receipt.clone();
            bad[key] = Value::Null;
            assert!(!verify(&bad));
        }
    }

    #[test]
    fn stopping_defers_hermes_pre_spawn_instead_of_needs_host_or_spawning() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().canonicalize()?;
        let j = Job {
            id: Uuid::new_v4().to_string(),
            session: format!("local-{}", "ab".repeat(32)),
            target: Target::Hermes,
            codex_idle_only: false,
            agy_model: None,
            hermes: None,
            cwd: home.clone(),
            source: Source::Signal {
                name: "hermes-stop".into(),
            },
            cursor: Cursor::default(),
            delivery: None,
            stop_after: None,
            since: 0,
            until: None,
            lifetime: None,
            phase: Phase::Dispatching,
            emitted: true,
            generation: 1,
            worker: 1,
            changed: 0,
            attempts: 0,
            retry: 0,
            fault: None,
            reader: None,
            case: None,
            runtime: Default::default(),
        };

        // Stopping immediately defers even when state.db is absent.
        assert_eq!(send_with(&home, &j, || true)?, dispatch::Outcome::Defer);

        // Stopping flipping true during pre-spawn setup also defers instead of NeedsHost.
        let mut checks = 0u32;
        let outcome = send_with(&home, &j, || {
            checks += 1;
            checks >= 2
        })?;
        assert_eq!(outcome, dispatch::Outcome::Defer);
        assert_eq!(
            send_with(&home, &j, || false)?,
            dispatch::Outcome::State(Phase::NeedsHost)
        );
        Ok(())
    }
}
