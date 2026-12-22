//! Consumer for the first-party CLI's documented "agy usage --json" output.
//! No provider credentials, model calls, polling or quota changes. An explicit
//! producer knows the account and watch generation and supplies a fresh sample.
use super::*;
use agent_wake::turn::{Harness, Turn};
use std::{
    collections::BTreeMap,
    io::{Read, Seek},
    process::Stdio,
    time::Instant,
};

const MAX: u64 = 1024 * 1024;

#[derive(Deserialize)]
struct Response {
    status: String,
    command: Usage,
}
#[derive(Deserialize)]
struct Usage {
    name: String,
    data: Data,
}
#[derive(Deserialize)]
struct Data {
    groups: Vec<Group>,
}
#[derive(Deserialize)]
struct Group {
    buckets: Vec<Bucket>,
}
#[derive(Deserialize)]
struct Bucket {
    id: String,
    remaining_fraction: Option<f64>,
}

fn buckets(bytes: &[u8]) -> Result<BTreeMap<String, f64>> {
    let msg: Response = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!("expected one agy usage --json response"))?;
    ensure!(
        msg.status == "SUCCESS" && msg.command.name == "usage",
        "Antigravity usage query failed"
    );
    let mut values = BTreeMap::new();
    let mut seen = HashSet::new();
    for group in msg.command.data.groups {
        for bucket in group.buckets {
            ensure!(
                sources::valid_bucket(&bucket.id) && seen.insert(bucket.id.clone()),
                "invalid or ambiguous Antigravity bucket"
            );
            if let Some(value) = bucket.remaining_fraction {
                ensure!((0.0..=1.0).contains(&value), "invalid quota fraction");
                values.insert(bucket.id, value);
            }
        }
    }
    ensure!(!values.is_empty(), "no fractional Antigravity quotas");
    Ok(values)
}

pub(super) fn run(store: &Store, id: Option<String>, generation: Option<u32>) -> Result<()> {
    // Read outside state.lock. A slow producer must never delay other watches.
    let mut data = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= MAX, "usage sample too large");
    let samples = buckets(&data)?;
    let Some(id) = id else {
        output!("{}", serde_json::json!({"remaining_fraction":samples}));
        return Ok(());
    };
    let receipt = submit(
        store,
        &uuid(&id)?,
        generation.context("generation required")?,
        &samples,
    )?;
    output!("{}", receipt);
    Ok(())
}

fn submit(
    store: &Store,
    id: &str,
    generation: u32,
    samples: &BTreeMap<String, f64>,
) -> Result<serde_json::Value> {
    let _guard = store.lock("state.lock")?;
    let mut j = store.get(id)?;
    j.check_generation(Some(generation))?;
    let Source::AgyUsage {
        ref bucket,
        percent,
    } = j.source
    else {
        bail!("expected an agy-usage watch")
    };
    ensure!(
        (1..=100).contains(&percent) && j.until.is_none_or(|until| until > now()),
        "invalid or expired usage watch"
    );
    let remaining = samples
        .get(bucket)
        .context("missing selected fractional bucket")?;
    let high = *remaining <= f64::from(100 - percent) / 100.0;
    let was_high = j.cursor.last.is_some();
    let crossed = !j.emitted && high && !was_high;
    if !j.emitted {
        ensure!(j.phase == Phase::Armed, "usage watch is not armed");
        if high != was_high {
            j.cursor.last = high.then(|| "high".to_owned());
            if crossed {
                j.mark_emitted(None)?;
            }
            j.changed = now();
            store.save(&j)?;
        }
    }
    Ok(
        serde_json::json!({"id":id,"generation":j.generation,"crossed":crossed,"state":j.phase,"emitted":j.emitted}),
    )
}

/// This is an explicit, bounded foreground producer. It is never run from
/// launchd, by a source reader, as part of installation or by a dashboard.
#[derive(clap::Args)]
pub(super) struct Follow {
    id: String,
    #[arg(long)]
    generation: u32,
    /// Exact session whose next completed turns should trigger a fresh query.
    #[arg(long)]
    from_session: String,
    /// Select the observed transcript. Usage always comes from the CLI login.
    #[arg(long, value_enum, default_value = "agy")]
    harness: Harness,
    /// Time to follow, e.g. 30m or 1h. Maximum 7d.
    #[arg(long,default_value_t=3600,value_parser=duration::seconds::<1, 604800>)]
    timeout: u64,
}

fn query(home: &Path, seconds: u64) -> Result<BTreeMap<String, f64>> {
    let cli = home.join(".local/bin/agy");
    let meta = cli
        .symlink_metadata()
        .context("Install agy in ~/.local/bin or pipe agy usage --json into agy-sample")?;
    ensure!(
        meta.is_file() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
        "untrusted agy executable"
    );
    let temp = tempfile::Builder::new()
        .prefix("agent-wake-quota-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    // Do not let provider output reach a terminal or an agent conversation.
    let mut file = tempfile::tempfile_in(temp.path())?;
    let status = Command::new(deadline::path()?)
        .args(["-k", "2", &seconds.clamp(1, 75).to_string()])
        .arg(cli)
        .args(["usage", "--json"])
        .current_dir(temp.path())
        .env_clear()
        .envs(
            ["PATH", "USER", "LOGNAME", "TMPDIR", "LANG"]
                .iter()
                .filter_map(|&key| std::env::var_os(key).map(|value| (key, value))),
        )
        .env("HOME", home)
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(Stdio::null())
        .status()?;
    ensure!(
        status.success(),
        "agy usage failed. Check the CLI login and connection before resuming"
    );
    ensure!(file.metadata()?.len() <= MAX, "usage sample too large");
    file.rewind()?;
    let mut data = Vec::new();
    file.take(MAX + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= MAX, "usage sample too large");
    buckets(&data)
}

pub(super) fn follow(store: &Store, options: Follow) -> Result<()> {
    let Follow {
        id,
        generation,
        from_session,
        harness,
        timeout,
    } = options;
    let id = uuid(&id)?;
    ensure!(
        matches!(harness, Harness::Agy | Harness::AgyApp | Harness::AgyIde),
        "use an Antigravity transcript"
    );
    let mut source = Turn {
        from_session,
        harness,
        from_profile: None,
        transcript: None,
    };
    source.normalize()?;
    let end = Instant::now() + Duration::from_secs(timeout);
    let mut initial = true;
    let mut cursor = None;
    loop {
        let mut events = Events::new()?;
        let watch = store.observed(&id, &mut events)?;
        watch.check_generation(Some(generation))?;
        ensure!(
            matches!(watch.source, Source::AgyUsage { .. }),
            "expected an agy-usage watch"
        );
        ensure!(
            !(matches!(
                (source.harness, watch.target),
                (Harness::Agy, Target::Agy) | (Harness::AgyApp, Target::AgyApp)
            ) && watch.session == source.from_session),
            "cannot follow the destination"
        );
        ensure!(
            watch.phase == Phase::Armed && !watch.emitted,
            "usage watch is no longer armed"
        );
        let current = now();
        let remaining = end
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(watch.until.map_or(timeout, |until| {
                until.saturating_sub(current).max(0) as u64
            })));
        ensure!(!remaining.is_zero(), "foreground quota follow timed out");
        if cursor.is_none() {
            cursor = Some(source.snapshot(&store.home)?);
        }
        let cur = cursor.as_mut().context("missing origin")?;
        source.subscribe(&store.home, cur, &mut events)?;
        if initial || source.check(&store.home, cur)? {
            initial = false;
            let samples = query(&store.home, remaining.as_secs())?;
            ensure!(Instant::now() < end, "foreground quota follow timed out");
            let result = submit(store, &id, generation, &samples)?;
            if result["emitted"] == true {
                output!("{}", result);
                return Ok(());
            }
            // Subscribe again and consume only turns after the saved position.
            continue;
        }
        events.wait(remaining)?;
    }
}
