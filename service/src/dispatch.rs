use crate::*;
use std::io::{Read, Seek};
use std::process::Stdio;

pub(super) fn codex_path(home: &Path) -> Result<PathBuf> {
    for exe in [
        PathBuf::from(
            "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
        ),
        PathBuf::from("/Applications/Codex.app/Contents/Resources/codex"),
        home.join(".npm-global/bin/codex"),
        home.join(".local/bin/codex"),
        PathBuf::from("/opt/homebrew/bin/codex"),
        PathBuf::from("/usr/local/bin/codex"),
    ] {
        if exe.is_file() {
            return Ok(exe);
        }
    }
    bail!("Codex CLI not installed")
}
fn validate_common(home: &Path, job: &Job) -> Result<()> {
    ensure!(job.cwd.is_dir(), "missing session directory");
    if let Some(key) = &job.case {
        job.check_identity()?;
        let root = home.join("Library/Application Support/Agent Wake/briefs");
        let dir = root.symlink_metadata().context("missing private briefs")?;
        let note = root
            .join(format!("{key}.md"))
            .symlink_metadata()
            .context("missing private brief")?;
        ensure!(
            dir.is_dir()
                && note.is_file()
                && note.len() > 0
                && note.len() <= 65_536
                && note.nlink() == 1,
            "invalid brief"
        );
        for m in [dir, note] {
            // SAFETY: geteuid has no preconditions.
            ensure!(
                m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0,
                "private brief required"
            );
        }
    }
    if job.target != Target::Wait {
        deadline::path()?;
    }
    Ok(())
}

pub(super) fn validate_codex_prereqs(home: &Path, job: &Job) -> Result<()> {
    validate_common(home, job)?;
    let _ = codex_path(home)?;
    Ok(())
}

pub fn validate(home: &Path, job: &Job) -> Result<()> {
    validate_common(home, job)?;
    match job.target {
        Target::Wait => (),
        Target::Hermes => hermes::validate(home, job)?,
        Target::Codex => {
            let _ = codex_path(home)?;
            validate_codex_thread(home, &job.session)?;
        }
        Target::Agy => {
            ensure!(
                home.join(".local/bin/agy").is_file(),
                "Antigravity CLI not installed"
            );
            if !home
                .join(".gemini/antigravity-cli/conversations")
                .join(format!("{}.db", job.session))
                .is_file()
            {
                if agy_app::has_conversation(home, &job.session) {
                    bail!("conversation belongs to Antigravity App, use --target agy-app");
                }
                bail!("local Antigravity CLI conversation required");
            }
        }
        Target::AgyApp => agy_app::validate(home, job)?,
    }
    Ok(())
}

pub(super) fn codex_thread_active(home: &Path, session: &str) -> Result<bool> {
    let c = sources::read_db(&home.join(".codex/state_5.sqlite"))?;
    let active: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1 AND archived=0)",
        [session],
        |r| r.get(0),
    )?;
    Ok(active)
}

pub(super) fn validate_codex_thread(home: &Path, session: &str) -> Result<()> {
    ensure!(
        codex_thread_active(home, session)?,
        "unknown or archived Codex thread"
    );
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    State(Phase),
    CodexQueued(String),
    Defer,
    Rearm,
    Finish,
}
pub fn send(home: &Path, job: &Job) -> Result<Outcome> {
    if listener::stopping() {
        return Ok(Outcome::Defer);
    }
    let pre_spawn = || {
        if listener::stopping() {
            Outcome::Defer
        } else {
            Outcome::State(Phase::NeedsHost)
        }
    };
    match job.target {
        Target::Codex => return codex::send(home, job),
        Target::AgyApp => return agy_app::send(home, job),
        Target::Wait => bail!("a local wait cannot dispatch"),
        Target::Hermes => {
            if validate_common(home, job).is_err() {
                return Ok(pre_spawn());
            }
            return hermes::send(home, job);
        }
        Target::Agy => {
            if validate(home, job).is_err() {
                return Ok(pre_spawn());
            }
        }
    }
    let Ok(packet) = agy::Transfer::create(home, job) else {
        return Ok(pre_spawn());
    };
    let Ok(mut out) = tempfile::tempfile() else {
        return Ok(pre_spawn());
    };
    let Ok(watchdog) = deadline::path() else {
        return Ok(pre_spawn());
    };
    let Some(packet_path) = packet.path().to_str() else {
        return Ok(pre_spawn());
    };
    let Ok(stdout) = out.try_clone() else {
        return Ok(pre_spawn());
    };
    let mut cmd = Command::new(watchdog);
    cmd.current_dir(&job.cwd)
        .args(["-k", "10", "900"])
        .arg(home.join(".local/bin/agy"))
        .args([
            "--conversation",
            &job.session,
            "--add-dir",
            packet_path,
            "--print",
            packet.prompt(job),
            "--print-timeout",
            "14m",
            "--output-format",
            "json",
            "--sandbox",
            "--disable-slash-commands",
            "--settings",
            r#"{"useG1Credits":false}"#,
        ]);
    if let Some(model) = &job.agy_model {
        cmd.args(["--model", model]);
    }
    if listener::stopping() {
        return Ok(Outcome::Defer);
    }
    let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::null())
        .spawn()
    else {
        return Ok(pre_spawn());
    };
    let exit = child.wait()?;
    if !exit.success() {
        return Ok(Outcome::State(Phase::Uncertain));
    }
    out.rewind()?;
    let parsed: serde_json::Value = serde_json::from_reader(out.take(8_000_000))?;
    Ok(packet.verify(job, &parsed))
}
