//! Measure end-to-end CLI wake latency with a private HOME and a live service.
use anyhow::{Context, Result, ensure};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn report(name: &str, mut samples: Vec<u128>) {
    samples.sort();
    let n = samples.len();
    println!(
        "{name}: n={n} median={}us p95={}us max={}us",
        samples[n / 2],
        samples[(n * 95).div_ceil(100) - 1],
        samples[n - 1]
    );
}
fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .context("pass a release binary path")?;
    let path = Path::new(&path).canonicalize()?;
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let init = |args: &[&str]| {
        let mut cmd = Command::new(&path);
        cmd.args(args).env("HOME", home).current_dir(home);
        cmd
    };
    let run = |args: &[&str]| -> Result<String> {
        let out = init(args).output()?;
        ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8(out.stdout)?)
    };
    let watch = |kind: &str, name: &str| {
        init(&["watch", "--target", "wait", kind, name])
            .stdout(Stdio::piped())
            .spawn()
    };
    let id = |mut child: Child| -> Result<String> {
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)?;
        ensure!(child.wait()?.success(), "arm failed");
        Ok(serde_json::from_str::<serde_json::Value>(&line)?["id"]
            .as_str()
            .context("missing id")?
            .to_owned())
    };
    let anchor = watch("signal", "anchor")?;
    let t = Instant::now();
    let dir = home.join("Library/Application Support/Agent Wake/pending");
    while !std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_some()) {
        ensure!(t.elapsed() < Duration::from_secs(3), "start timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
    let _server = Worker(init(&["serve"]).spawn()?);
    let anchor = id(anchor)?;
    for kind in ["signal", "file"] {
        let mut samples = vec![];
        let job = id(watch(kind, kind)?)?;
        for i in 0..31 {
            if i > 0 {
                let _ = run(&["rearm", &job])?;
            }
            let t = Instant::now();
            if kind == "file" {
                std::fs::write(home.join(kind), vec![b'x'; i + 1])?;
            } else {
                run(&["emit", &job])?;
            }
            let result = run(&["await", &job, "--timeout", "3"])?;
            ensure!(result.contains("matched"));
            samples.push(t.elapsed().as_micros());
        }
        report(kind, samples);
        run(&["finish", &job])?;
    }
    run(&["cancel", &anchor])?;
    Ok(())
}
