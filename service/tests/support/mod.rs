use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    path::Path,
    process::{Child, Command},
};

pub fn command(h: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_agent-wake"));
    c.current_dir(h)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HOME", h)
        .env("TMPDIR", std::env::temp_dir())
        .args(args);
    c
}
pub fn run(h: &Path, args: &[&str]) -> Result<Value> {
    let out = command(h, args).output()?;
    ensure!(
        out.status.success(),
        "{:?} {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(serde_json::from_slice(&out.stdout).unwrap_or_default())
}
pub struct Service(Child);
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub fn start(h: &Path) -> Result<Service> {
    Ok(Service(command(h, &["serve"]).spawn()?))
}

/// Simulate launchd reacting to the first atomic registration. No polling.
pub fn first(h: &Path, args: &[&str]) -> Result<(Service, Value)> {
    first_command(h, &mut command(h, args))
}
pub fn first_command(h: &Path, cmd: &mut Command) -> Result<(Service, Value)> {
    use std::{process::Stdio, time::Duration};
    run(h, &["list"])?;
    let mut ev = agent_wake::events::Events::new()?;
    ev.watch(&h.join("Library/Application Support/Agent Wake/pending"))?;
    let mut child = cmd.stdout(Stdio::piped()).spawn()?;
    if !ev.wait(Duration::from_secs(8))? {
        let _ = child.kill();
        let _ = child.wait();
        anyhow::bail!("no initial registration");
    }
    let service = start(h)?;
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "initial registration failed");
    Ok((service, serde_json::from_slice(&output.stdout)?))
}
