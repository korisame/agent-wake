//! Opt-in, text-only Hermes oneshot delivery. Hermes -z can otherwise
//! auto-approve tools. Keep this route to a single local subscription session,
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
const PROVIDER: &str = "openai-codex";
pub use agent_wake::turn::hermes_id as identity;
pub fn path(home: &Path) -> Result<PathBuf> {
    let path = home.join(".local/bin/hermes");
    ensure!(path.is_file(), "Hermes CLI required");
    Ok(path)
}

fn session(home: &Path, job: &Job) -> Result<(Connection, String)> {
    identity(&job.session)?;
    let db = sources::read_db(&home.join(".hermes/state.db"))?;
    let (model, cwd):(String,String)=db.query_row(
        "SELECT model,cwd FROM sessions
         WHERE id=?1 AND source='oneshot' AND archived=0
           AND billing_provider='openai-codex' AND billing_mode='subscription_included'
           AND billing_base_url='https://chatgpt.com/backend-api/codex'
           AND cost_status='included'
           AND (model_config IS NULL OR (json_valid(model_config) AND
             (json_type(model_config, '$.gateway_runtime') IS NULL OR
              (json_extract(model_config,'$.gateway_runtime.provider')='openai-codex'
               AND json_extract(model_config,'$.gateway_runtime.fallback_active')=0
               AND json_extract(model_config,'$.gateway_runtime.base_url')='https://chatgpt.com/backend-api/codex'))))",
        [&job.session], |r|Ok((r.get(0)?,r.get(1)?)))
        .context("dedicated local Hermes oneshot with ChatGPT subscription required")?;
    ensure!(
        model.starts_with("gpt-")
            && model.len() <= 96
            && model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && Path::new(&cwd).canonicalize()? == job.cwd.canonicalize()?,
        "Hermes session mismatch"
    );
    Ok((db, model))
}
pub fn validate(home: &Path, job: &Job) -> Result<()> {
    path(home)?;
    session(home, job)?;
    Ok(())
}
fn confirmed(v: &Value, id: &str, model: &str) -> bool {
    v["session_id"] == id
        && v["completed"] == true
        && v["failed"] == false
        && v["interrupted"] == false
        && v["partial"] == false
        && v["model"] == model
        && v["provider"] == PROVIDER
        && v["cost_status"] == "included"
        && v["api_calls"].as_u64().is_some_and(|n| n > 0)
}
pub fn send(home: &Path, job: &Job) -> Result<Phase> {
    let message = trigger(job.cursor.ending);
    let (db, model) = session(home, job)?;
    let start: i64 = db.query_row("SELECT COALESCE(MAX(id),0) FROM messages", [], |r| r.get(0))?;
    drop(db);
    let temp = tempfile::Builder::new()
        .prefix("agent-wake-hermes-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let receipt = temp.path().join("usage.json");
    let status = Command::new("/usr/bin/timeout")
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
        .env("HERMES_HOME", home.join(".hermes"))
        .args(["-k", "10", "900"])
        .arg(path(home)?)
        .args([
            "--safe-mode",
            "--provider",
            PROVIDER,
            "--toolsets",
            "todo",
            "--resume",
            &job.session,
            "--in",
        ])
        .arg(&job.cwd)
        .arg("--usage-file")
        .arg(&receipt)
        .args(["-z", message])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Ok(Phase::Uncertain);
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
    if !confirmed(&v, &job.session, &model) {
        return Ok(Phase::Uncertain);
    }
    let (db, again) = session(home, job)?;
    // Verify that exactly one new user event and one completed reply actually
    // persisted, in that order. Never read or store the reply's content.
    let matched:bool=db.query_row(
        "SELECT count(*) FILTER (WHERE role='user')=1
           AND count(*) FILTER (WHERE role='assistant' AND finish_reason='stop' AND length(content)>0)=1
           AND max(id) FILTER (WHERE role='user' AND content=?3)
             < max(id) FILTER (WHERE role='assistant' AND finish_reason='stop')
         FROM messages NOT INDEXED WHERE id>?1 AND session_id=?2 AND active=1",
        params![start,job.session,message],|r|r.get::<_,Option<bool>>(0))?.unwrap_or(false);
    Ok(if matched && model == again {
        Phase::Resumed
    } else {
        Phase::Uncertain
    })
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
        assert!(confirmed(&receipt, &sid, "gpt-test"));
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
            assert!(!confirmed(&bad, &sid, "gpt-test"));
        }
    }
}
