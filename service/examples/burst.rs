//! Bounded, opt-in exercise of the real CLI at capacity. No model, launchd,
//! user state or real account. Run under an external timeout on a test Mac.
use agent_wake::events::Events;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
const JOBS: usize = 63;

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
impl ChildGuard {
    fn join(mut self) -> Result<Value> {
        let mut v = Vec::new();
        self.0
            .stdout
            .take()
            .context("missing output")?
            .take(64 * 1024)
            .read_to_end(&mut v)?;
        ensure!(self.0.wait()?.success(), "child failed");
        Ok(serde_json::from_slice(&v)?)
    }
}
struct Lab {
    root: tempfile::TempDir,
    exe: PathBuf,
}
impl Lab {
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(&self.exe);
        c.env_clear()
            .env("HOME", self.root.path())
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .current_dir(self.root.path())
            .stdin(Stdio::null())
            .args(args);
        c
    }
    fn spawn(&self, args: &[&str]) -> Result<ChildGuard> {
        Ok(ChildGuard(
            self.command(args).stdout(Stdio::piped()).spawn()?,
        ))
    }
    fn run(&self, args: &[&str]) -> Result<()> {
        ensure!(
            self.command(args).stdout(Stdio::null()).status()?.success(),
            "operation failed: {args:?}"
        );
        Ok(())
    }
    fn refuse(&self, args: &[&str]) -> Result<()> {
        ensure!(
            !self
                .command(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?
                .success(),
            "unexpected acceptance: {args:?}"
        );
        Ok(())
    }
    fn start(&self) -> Result<ChildGuard> {
        self.spawn(&["serve"])
    }
    fn folder(&self, name: &str) -> PathBuf {
        self.root
            .path()
            .join("Library/Application Support/Agent Wake")
            .join(name)
    }
}
fn check(j: &Value, state: &str, g: u32) -> Result<String> {
    ensure!(
        j["target"] == "wait" && j["state"] == state && j["generation"] == g,
        "generation or state mismatch"
    );
    Ok(j["id"].as_str().context("missing ID")?.to_owned())
}
fn replace(p: &Path, n: usize, g: u32) -> Result<()> {
    let tmp = p.join("partial");
    fs::write(&tmp, format!("round {g} item {n}"))?;
    fs::rename(&tmp, p.join(n.to_string()))?;
    Ok(())
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let exe =
        PathBuf::from(args.next().context("pass the agent-wake executable")?).canonicalize()?;
    let rounds: u32 = args.next().unwrap_or_else(|| "3".to_owned()).parse()?;
    ensure!(
        (1..=64).contains(&rounds) && args.next().is_none(),
        "use 1..64 rounds"
    );
    let lab = Lab {
        root: tempfile::tempdir()?,
        exe,
    };
    lab.run(&["list"])?;
    let mut ev = Events::new()?;
    ev.watch(&lab.folder("pending"))?;
    let anchor = lab.spawn(&["watch", "--target", "wait", "signal", "anchor"])?;
    ensure!(ev.wait(Duration::from_secs(8))?, "missing registration");
    let mut listener = Some(lab.start()?);
    let keep = check(&anchor.join()?, "armed", 1)?;
    let mut ids = Vec::new();
    let mut times = Vec::new();
    let mut restarts = 0;
    for g in 1..=rounds {
        let generation = g.to_string();
        let start = Instant::now();
        for n in 0..JOBS {
            if g == 1 {
                let kind = if n % 2 == 0 { "signal" } else { "file" };
                let w = lab
                    .spawn(&["watch", "--target", "wait", kind, &n.to_string()])?
                    .join()?;
                let id = check(&w, "armed", g)?;
                ensure!(!ids.contains(&id), "duplicate identity");
                ids.push(id);
            } else {
                let w = lab
                    .spawn(&["rearm", &ids[n], "--generation", &(g - 1).to_string()])?
                    .join()?;
                ensure!(check(&w, "armed", g)? == ids[n], "new ID after rearm");
            }
        }
        let arm_ms = start.elapsed().as_millis();
        ensure!(
            fs::read_dir(lab.folder("pending"))?.count() == JOBS + 1,
            "missing live watch"
        );
        lab.refuse(&["watch", "--target", "wait", "signal", "one-too-many"])?;
        if g > 1 {
            lab.refuse(&["emit", &ids[0], "--generation", &(g - 1).to_string()])?;
        }
        let mut readers = Vec::new();
        for id in &ids {
            readers.push(lab.spawn(&[
                "await",
                id,
                "--generation",
                &generation,
                "--timeout",
                "60",
            ])?);
        }
        let offline = g % 2 == 0;
        if offline {
            drop(listener.take());
            restarts += 1;
        }
        let t = Instant::now();
        let mut producers = Vec::new();
        for (n, id) in ids.iter().enumerate().rev() {
            if n % 2 == 0 {
                producers.push(lab.spawn(&["emit", id, "--generation", &generation])?);
            } else {
                replace(lab.root.path(), n, g)?;
            }
        }
        for child in producers {
            child.join()?;
        }
        lab.run(&["emit", &ids[0], "--generation", &generation])?;
        if offline {
            listener = Some(lab.start()?);
        }
        for (child, id) in readers.into_iter().zip(&ids) {
            ensure!(
                check(&child.join()?, "matched", g)? == *id,
                "response crossed watches"
            );
        }
        let ms = t.elapsed().as_millis();
        times.push(ms);
        ensure!(
            fs::read_dir(lab.folder("results"))?.count() == JOBS,
            "wrong number of results"
        );
        println!("round={g} offline={offline} arm_ms={arm_ms} burst_ms={ms} verified={JOBS}");
    }
    for id in ids {
        lab.run(&["finish", &id, "--generation", &rounds.to_string()])?;
    }
    lab.run(&["cancel", &keep, "--generation", "1"])?;
    for folder in ["pending", "results", "quarantine"] {
        ensure!(
            fs::read_dir(lab.folder(folder))?.next().is_none(),
            "residual {folder}"
        );
    }
    times.sort_unstable();
    println!(
        "confirmed={} restarts={} median_burst_ms={} max_burst_ms={} residual=0",
        rounds as usize * JOBS,
        restarts,
        times[times.len() / 2],
        times.last().unwrap()
    );
    Ok(())
}
