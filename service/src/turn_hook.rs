//! A hook never decides whether a client may stop. It can only ring an
//! already armed local signal for one specific session and generation.
use super::{Job, Source, Store, now, uuid};
use agent_wake::turn::Ending;
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, json};
use std::{io::Read, path::Path};

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Client {
    Gemini,
    Copilot,
}

#[derive(Debug, Args)]
pub(super) struct Options {
    #[arg(long, value_enum)]
    client: Client,
    /// Exact session UUID from the producing client.
    #[arg(long)]
    from_session: String,
    /// Watch ID returned by watch ... signal.
    #[arg(long)]
    id: String,
    #[arg(long, value_parser=clap::value_parser!(u32).range(1..))]
    generation: u32,
    /// Print a JSON fragment for a private client profile. Never edit the profile.
    #[arg(long)]
    config: bool,
}

// Do not deserialize prompt, response, file paths, or tool inputs into strings.
// Require the client's main loop shape, including the retry flag. Copilot's
// subagentStop also uses end_turn, but it includes an agentId.
#[derive(Deserialize)]
struct Stop {
    session_id: Option<String>,
    #[serde(rename = "sessionId")]
    copilot_id: Option<String>,
    hook_event_name: Option<String>,
    #[serde(rename = "stopReason")]
    reason: Option<String>,
    stop_hook_active: Option<bool>,
    #[serde(alias = "agentId")]
    agent_id: Option<IgnoredAny>,
    #[serde(alias = "agentType")]
    agent_type: Option<IgnoredAny>,
}

impl Options {
    fn accepts(&self, input: impl Read) -> Result<bool> {
        let mut limited = input.take((8 << 20) + 1);
        let event: Stop = serde_json::from_reader(&mut limited)
            .map_err(|_| anyhow::anyhow!("invalid client hook input"))?;
        ensure!(limited.limit() > 0, "client hook input too large");
        if event.stop_hook_active != Some(false)
            || event.agent_id.is_some()
            || event.agent_type.is_some()
        {
            return Ok(false);
        }
        let session = Some(self.from_session.as_str());
        Ok(match self.client {
            Client::Gemini => {
                event.hook_event_name.as_deref() == Some("AfterAgent")
                    && event.session_id.as_deref() == session
                    && event.copilot_id.is_none()
                    && event.reason.is_none()
            }
            Client::Copilot => {
                event.reason.as_deref() == Some("end_turn")
                    && event.copilot_id.as_deref() == session
                    && event.session_id.is_none()
                    && event.hook_event_name.is_none()
            }
        })
    }

    fn fragment(&self, path: &Path) -> Result<Value> {
        // Both clients pass a command string through a shell. No values from
        // stdin, a source label, or a working directory enter this command.
        let path = path.to_str().context("UTF-8 executable path required")?;
        ensure!(
            path.starts_with('/')
                && path
                    .chars()
                    .all(|c| c.is_alphanumeric() || "/._- ".contains(c)),
            "use an absolute executable path with letters, digits, spaces, dots, underscores or hyphens"
        );
        let client = self
            .client
            .to_possible_value()
            .context("invalid hook client")?;
        let command = format!(
            "'{path}' turn-hook --client {} --from-session {} --id {} --generation {}",
            client.get_name(),
            uuid(&self.from_session)?,
            uuid(&self.id)?,
            self.generation
        );
        Ok(match self.client {
            Client::Gemini => json!({"hooks":{"AfterAgent":[{"matcher":"*","hooks":[
                {"name":"agent-wake","type":"command","command":command,"timeout":10000}
            ]}]}}),
            Client::Copilot => json!({"version":1,"hooks":{"agentStop":[
                {"type":"command","bash":command,"timeoutSec":10}
            ]}}),
        })
    }

    fn pending(&self, job: &Job) -> bool {
        job.generation == self.generation
            && job.pending_only()
            && job.until.is_none_or(|t| t > now())
    }
}

pub(super) fn run(home: &Path, opts: Options) -> Result<()> {
    uuid(&opts.from_session)?;
    uuid(&opts.id)?;
    if !opts.config && !opts.accepts(std::io::stdin().lock())? {
        output!("{{}}");
        return Ok(());
    }
    let store = Store::new(home.to_path_buf())?;
    let _guard = store.lock("state.lock")?;
    if !opts.config && !store.path(&opts.id, true).try_exists()? {
        // A later turn can still invoke an old temporary hook after closure.
        output!("{{}}");
        return Ok(());
    }
    let mut job = store.get(&opts.id)?;
    ensure!(
        matches!(job.source, Source::Signal { .. }),
        "expected a signal watch"
    );
    if opts.config {
        ensure!(
            opts.pending(&job),
            "expected a pending signal for the selected generation"
        );
        output!(
            "{}",
            opts.fragment(&std::env::current_exe()?.canonicalize()?)?
        );
    } else {
        if opts.pending(&job) {
            job.mark_emitted(Some(Ending::Completed))?;
            store.save(&job)?;
        }
        // No tool output, instructions or receipt details go back to a model.
        output!("{{}}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn options() -> Options {
        Options {
            client: Client::Gemini,
            id: uuid::Uuid::new_v4().to_string(),
            from_session: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            config: false,
        }
    }
    #[test]
    fn command_contains_only_a_quoted_absolute_path_and_typed_selectors() {
        let mut opts = options();
        let executable = Path::new("/Application Support/Tools/Agent Wake");
        assert!(opts.fragment(executable).is_ok());
        for unsafe_path in [
            "relative",
            "/bad'name",
            "/$(id)",
            "/two\nlines",
            "/a;touch b",
            "/`date`",
        ] {
            assert!(opts.fragment(Path::new(unsafe_path)).is_err());
        }
        opts.from_session.push_str(" && id");
        assert!(opts.fragment(executable).is_err());
    }
    #[test]
    fn reject_oversized_malformed_or_ambiguous_input_without_echoing_data() {
        let opts = options();
        for raw in [
            "",
            "not-json",
            r#"{"session_id":"secret","session_id":"second"}"#,
            r#"{"session_id":"secret"}{}"#,
        ] {
            let err = opts.accepts(raw.as_bytes()).unwrap_err().to_string();
            assert_eq!(err, "invalid client hook input");
        }
        let mut raw = serde_json::to_vec(&json!({
            "session_id": opts.from_session,
            "hook_event_name": "AfterAgent",
            "stop_hook_active": false,
        }))
        .unwrap();
        raw.resize(8 << 20, b' ');
        assert!(opts.accepts(raw.as_slice()).unwrap());
        raw.push(b' ');
        assert!(opts.accepts(raw.as_slice()).is_err());
        assert!(!opts.accepts(b"{}".as_slice()).unwrap());
    }
}
