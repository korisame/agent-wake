//! Private state, durable commits, generation checks and reader activation.
use super::*;
pub(super) fn lock_exclusive(file: &File) -> std::io::Result<()> {
    loop {
        match file.lock() {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

pub(super) fn try_lock_exclusive(file: &File) -> std::io::Result<bool> {
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(true),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
            Err(std::fs::TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::Interrupted => {
                continue;
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

pub(super) fn try_lock_shared(file: &File) -> std::io::Result<bool> {
    loop {
        match file.try_lock_shared() {
            Ok(()) => return Ok(true),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
            Err(std::fs::TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::Interrupted => {
                continue;
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// A concurrent fork can briefly retain a duplicate descriptor until exec.
/// Release the advisory lock at the end of our own critical section.
#[derive(Debug)]
pub(super) struct Guard(File);
impl Guard {
    pub(super) fn new(file: File) -> Self {
        Self(file)
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
#[cfg(test)]
impl Guard {
    pub(super) fn duplicate(&self) -> std::io::Result<File> {
        self.0.try_clone()
    }
}
pub(super) enum Rearm {
    Active,
    Finished,
}
fn state_dir(p: &Path, private: bool) -> Result<()> {
    // Validate each parent before creating a descendant. An untrusted link
    // must not even cause an empty directory to appear outside the store.
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(p)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let m = p.symlink_metadata()?;
    let mask = if private { 0o077 } else { 0o022 };
    ensure!(
        m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & mask == 0,
        "unsafe state directory"
    );
    Ok(())
}
#[derive(Clone)]
pub(super) struct Store {
    pub(super) home: PathBuf,
    pub(super) root: PathBuf,
}
impl Store {
    pub(super) fn new(home: PathBuf) -> Result<Self> {
        ensure!(
            home.is_absolute() && home.symlink_metadata()?.is_dir(),
            "invalid home"
        );
        let home = home.canonicalize()?;
        state_dir(&home, false)?;
        state_dir(&home.join("Library"), false)?;
        state_dir(&home.join("Library/Application Support"), false)?;
        let root = home.join("Library/Application Support/Agent Wake");
        state_dir(&root, true)?;
        for folder in ["pending", "results", "quarantine", "codex-outbox"] {
            state_dir(&root.join(folder), true)?;
        }
        Ok(Self { home, root })
    }
    fn lock_file(&self, name: &str) -> Result<File> {
        let f = File::options()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.root.join(name))?;
        let m = f.metadata()?;
        ensure!(
            m.is_file()
                && m.uid() == unsafe { libc::geteuid() }
                && m.nlink() == 1
                && m.mode() & 0o022 == 0,
            "unsafe lock"
        );
        Ok(f)
    }
    pub(super) fn try_lock(&self, name: &str) -> Result<Option<Guard>> {
        let file = self.lock_file(name)?;
        if try_lock_exclusive(&file)? {
            Ok(Some(Guard(file)))
        } else {
            Ok(None)
        }
    }
    pub(super) fn lock(&self, name: &str) -> Result<Guard> {
        let f = self.lock_file(name)?;
        if name == "service.lock" {
            ensure!(try_lock_exclusive(&f)?, "service already running");
        } else {
            lock_exclusive(&f)?;
        }
        Ok(Guard(f))
    }
    pub(super) fn folder(&self, live: bool) -> PathBuf {
        self.root.join(if live { "pending" } else { "results" })
    }
    pub(super) fn path(&self, id: &str, live: bool) -> PathBuf {
        self.folder(live).join(id)
    }
    pub(super) fn get(&self, id: &str) -> Result<Job> {
        uuid(id)?;
        let load = |live| -> Result<Job> {
            let j = Self::read_job(&self.path(id, live))?;
            ensure!(j.id == id && j.phase.active() == live, "inconsistent watch");
            Ok(j)
        };
        if !self.path(id, true).try_exists()? {
            return load(false);
        }
        let pending = load(true)?;
        // A crash between publishing the new state and retiring the old
        // one may leave both entries until the next listener startup.
        if self.path(id, false).try_exists()? {
            let result = load(false)?;
            if result.generation >= pending.generation {
                return Ok(result);
            }
        }
        Ok(pending)
    }
    // State commits replace or unlink this inode. Subscribe under the same
    // lock as the snapshot so readers neither miss a commit nor wake on
    // changes to unrelated watches.
    pub(super) fn observed(&self, id: &str, events: &mut Events) -> Result<Job> {
        let _guard = self.lock("state.lock")?;
        self.observed_locked(id, events)
    }
    // Caller holds state.lock throughout the entire snapshot.
    pub(super) fn observed_locked(&self, id: &str, events: &mut Events) -> Result<Job> {
        let j = self.get(id)?;
        events.watch(&self.path(id, j.phase.active()))?;
        Ok(j)
    }
    pub(super) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
        use std::io::Read;
        let f = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .context("unknown watch")?;
        let m = f.metadata()?;
        ensure!(
            m.is_file()
                && m.uid() == unsafe { libc::geteuid() }
                && m.nlink() == 1
                && m.len() <= 262144
                && m.permissions().mode() & 0o077 == 0,
            "invalid watch file"
        );
        let mut bytes = Vec::new();
        f.take(262145).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == m.len(), "changed state file");
        Ok(serde_json::from_slice(&bytes)?)
    }
    fn read_job(path: &Path) -> Result<Job> {
        let j: Job = Self::read_json(path)?;
        j.check_identity()?;
        Ok(j)
    }
    pub(super) fn quarantine(&self, path: &Path) -> Result<()> {
        let name = Uuid::new_v4().to_string();
        fs::rename(path, self.root.join("quarantine").join(name))?;
        Ok(())
    }
    pub(super) fn jobs(&self, live: bool) -> Result<Vec<Job>> {
        let mut jobs = vec![];
        for entry in fs::read_dir(self.folder(live))? {
            let path = entry?.path();
            let j = Self::read_job(&path)?;
            ensure!(path == self.path(&j.id, live), "inconsistent watch path");
            if j.phase.active() == live {
                jobs.push(j)
            }
        }
        Ok(jobs)
    }
    pub(super) fn save(&self, j: &Job) -> Result<()> {
        self.publish(&[j])
    }
    // One durability barrier per directory per group. Publish individually
    // synced results before retiring any prior states. Each ID can be
    // recovered independently if the process exits partway through.
    pub(super) fn publish(&self, jobs: &[&Job]) -> Result<()> {
        let Some(first) = jobs.first() else {
            return Ok(());
        };
        let live = first.phase.active();
        let mut changes = Vec::with_capacity(jobs.len());
        for j in jobs {
            ensure!(j.phase.active() == live, "mixed publish destinations");
            j.check_identity()?;
            let mut tmp = tempfile::NamedTempFile::new_in(&self.root)?;
            let bytes = serde_json::to_vec(j)?;
            ensure!(bytes.len() <= 262144, "watch too large");
            std::io::Write::write_all(&mut tmp, &bytes)?;
            tmp.as_file().sync_all()?;
            changes.push((tmp, &j.id));
        }
        for (tmp, id) in changes {
            tmp.persist(self.path(id, live))?;
        }
        File::open(self.folder(live))?.sync_all()?;
        let mut removed = false;
        for j in jobs {
            let old = self.path(&j.id, !live);
            if old.try_exists()? {
                fs::remove_file(old)?;
                removed = true;
            }
        }
        if removed {
            File::open(self.folder(!live))?.sync_all()?;
        }
        Ok(())
    }
    pub(super) fn commit_matches(&self, changes: &[(Job, Job)]) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let _guard = self.lock("state.lock")?;
        let mut ready = Vec::new();
        for (from, to) in changes {
            ensure!(
                to.id == from.id
                    && to.generation == from.generation
                    && to.phase == Phase::Matched
                    && to.target == Target::Wait,
                "invalid match"
            );
            if self.get(&to.id).ok().as_ref() == Some(from) {
                ready.push(to);
            }
        }
        self.publish(&ready)
    }
    pub(super) fn repair(&self) -> Result<()> {
        for live in [true, false] {
            for ent in fs::read_dir(self.folder(live))? {
                let p = ent?.path();
                let j = match Self::read_job(&p) {
                    Ok(job) if p == self.path(&job.id, live) => job,
                    _ => {
                        self.quarantine(&p)?;
                        continue;
                    }
                };
                if live
                    && self.path(&j.id, false).try_exists()?
                    && let Ok(result) = Self::read_job(&self.path(&j.id, false))
                {
                    if result.generation >= j.generation {
                        fs::remove_file(&p)?;
                        continue;
                    }
                    fs::remove_file(self.path(&j.id, false))?;
                }
                if j.phase.active() != live {
                    fs::rename(p, self.path(&j.id, !live))?;
                } else if !live && j.changed < now() - 7 * 86400 {
                    fs::remove_file(p)?;
                }
            }
        }
        // Clean up transient per-turn locks or worker bindings orphaned by SIGKILL.
        // Live owners hold an exclusive flock on these files while in use.
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let stale_transient = name
                .strip_prefix("codex-run-")
                .and_then(|id| uuid(id).ok())
                .is_some()
                || name
                    .strip_prefix("agy-app-run-")
                    .and_then(|id| uuid(id).ok())
                    .is_some()
                || name
                    .strip_prefix("await-")
                    .and_then(|s| s.strip_suffix(".lock"))
                    .and_then(|id| uuid(id).ok())
                    .is_some();
            if !stale_transient {
                continue;
            }
            let path = entry.path();
            let Ok(file) = File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&path)
            else {
                continue;
            };
            let Ok(meta) = file.metadata() else { continue };
            // SAFETY: geteuid has no preconditions.
            if meta.is_file()
                && meta.uid() == unsafe { libc::geteuid() }
                && meta.nlink() == 1
                && try_lock_exclusive(&file).is_ok_and(|locked| locked)
            {
                let _ = fs::remove_file(&path);
                let _ = file.unlock();
            }
        }
        Ok(())
    }
    pub(super) fn wait(
        &self,
        id: &str,
        timeout: u64,
        arm: bool,
        generation: Option<u32>,
    ) -> Result<Job> {
        let end = Instant::now() + Duration::from_secs(timeout.min(7 * 86400));
        loop {
            let mut ev = Events::new()?;
            let j = self.observed(id, &mut ev)?;
            j.check_generation(generation)?;
            if !j.phase.active()
                || j.phase == Phase::NeedsHost
                || (arm && j.worker != 0 && matches!(j.phase, Phase::Armed | Phase::Dispatching))
                // Report the registered generation if the next reconnect
                // cannot fit in the CLI's remaining verification window.
                || (arm
                    && j.phase == Phase::Retrying
                    && j.cursor.badge.is_some()
                    && j.retry > now() + end.saturating_duration_since(Instant::now()).as_secs() as i64)
            {
                return Ok(j);
            }
            ensure!(
                ev.wait(end.saturating_duration_since(Instant::now()))?,
                "timeout, check status of {id}, no cancellation performed"
            );
        }
    }
    pub(super) fn start(&self, j: &mut Job) -> Result<()> {
        if j.runtime.restored == 0 {
            ensure!(
                !self.root.join(".maintenance").try_exists()?,
                "installation in progress"
            );
        }
        if j.runtime.boot != recovery::boot()? {
            j.reader = None;
            j.runtime.birth = None;
        }
        j.runtime.boot = recovery::boot()?.to_owned();
        // launchd does not inherit the invoking app's access to protected folders.
        // Keep only affected watches and their delivery in the original host.
        let protected = |p: &Path| {
            [
                "Documents",
                "Desktop",
                "Downloads",
                "Library/Mail",
                "Library/Mobile Documents",
                "Library/CloudStorage",
            ]
            .iter()
            .any(|name| p.starts_with(self.home.join(name)))
                || p.starts_with("/Volumes")
        };
        // Antigravity can load tools from the originating workspace even
        // when the signal itself names no file.
        if matches!(j.target, Target::Agy | Target::Hermes)
            || matches!(
                j.source,
                Source::CodexUsage { .. }
                    | Source::Arrival(_)
                    | Source::LogLine(_)
                    | Source::HttpJson(_)
                    | Source::Turn(_)
                    | Source::Handoff(_)
                    | Source::WebBadge(_)
                    | Source::WindowBadge(_)
            )
            || matches!(
                j.source,
                Source::Artifact {
                    sha256: Some(_),
                    ..
                }
            )
            || j.source.app() == Some(App::Mail)
            || matches!(j.source, Source::Whatsapp { .. } | Source::AppAlert(_))
            || matches!(&j.source,Source::File {path} | Source::Artifact {path,..} if protected(path))
            || (j.target != Target::Wait && protected(&j.cwd))
        {
            if j.target != Target::Wait && recovery::alive(j, &Events::new()?) {
                return self.save(j);
            }
            j.runtime.bridge = false;
            j.runtime.unfiltered = false;
            use std::{os::unix::process::CommandExt, process::Stdio};
            let child = Command::new(std::env::current_exe()?)
                .args(["host-events", &j.id])
                // Live upgrades can start readers inside a disposable source
                // tree. Delivery still uses the recorded job workspace.
                .current_dir(&self.root)
                .env_clear()
                .envs(
                    [
                        "HOME", "PATH", "USER", "LOGNAME", "TMPDIR", "LANG", "LC_ALL",
                    ]
                    .iter()
                    .filter_map(|&key| std::env::var_os(key).map(|v| (key, v))),
                )
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()?;
            j.reader = Some(child.id());
            j.runtime.birth = Some(recovery::birth(child.id())?);
        }
        self.save(j)
    }
    // Caller holds state.lock. Retire a possible old pending entry first
    // so a crash cannot revive a previously published match.
    fn remove(&self, id: &str) -> Result<()> {
        uuid(id)?;
        for live in [true, false] {
            let p = self.path(id, live);
            if p.try_exists()? {
                fs::remove_file(&p)?;
                File::open(self.folder(live))?.sync_all()?;
            }
            ensure!(!p.try_exists()?, "removal failed");
        }
        Ok(())
    }
    pub(super) fn retire(&self, job: &Job, action: dashboard::Action) -> Result<()> {
        self.remove(&job.id)?;
        dashboard::record(self, job, action);
        Ok(())
    }
    pub(super) fn close(
        &self,
        id: &str,
        generation: Option<u32>,
        action: dashboard::Action,
    ) -> Result<Option<Job>> {
        uuid(id)?;
        match self.get(id) {
            Ok(j) => {
                j.check_generation(generation)?;
                ensure!(
                    j.cursor.quiet.is_none() || generation.is_some(),
                    "filtered watches require --generation"
                );
                if j.phase == Phase::Dispatching {
                    eprintln!("dispatch already started, removal cannot recall a turn")
                }
                self.retire(&j, action)?;
                return Ok(Some(j));
            }
            Err(error) if generation.is_some() => return Err(error),
            Err(_) => {}
        }
        self.remove(id)?;
        Ok(None)
    }
    // Caller holds state.lock and has checked the expected generation.
    pub(super) fn rearm(&self, j: &mut Job) -> Result<Rearm> {
        if let Some(limit) = j.stop_after {
            ensure!(
                matches!(
                    j.phase,
                    Phase::Matched | Phase::Queued | Phase::Resumed | Phase::Dispatching
                ) && (!j.source.messages() || j.cursor.matches.len() == 1),
                "unconfirmed delivery, verify the source before closing"
            );
            if j.generation == limit {
                ensure!(
                    j.cursor
                        .ending
                        .is_none_or(|v| v == agent_wake::turn::Ending::Completed),
                    "failed or interrupted result retained for review"
                );
                self.retire(j, dashboard::Action::Finished)?;
                return Ok(Rearm::Finished);
            }
        }
        ensure!(
            !matches!(j.source, Source::Process { .. }),
            "register a new process instance"
        );
        ensure!(
            matches!(
                j.phase,
                Phase::Matched
                    | Phase::Queued
                    | Phase::Resumed
                    | Phase::Dispatching
                    | Phase::Failed
                    | Phase::Uncertain
            ),
            "not rearmable"
        );
        ensure!(j.until.is_none_or(|t| t > now()), "expired");
        if !j.awaiting_review() || now() >= j.changed + 900 {
            j.reader = None;
            j.runtime.birth = None;
            j.runtime.bridge = false;
            j.runtime.unfiltered = false;
        }
        let active = self.jobs(true)?;
        j.check_chain(&active)?;
        ensure!(j.phase.active() || active.len() < 64, "watch limit reached");
        ensure!(
            !active
                .iter()
                .any(|other| other.id != j.id && (other.source == j.source || other.overlaps(j))),
            "source in use"
        );
        let prior = dashboard::Entry::from_job(j, dashboard::Action::Rearmed);
        j.phase = Phase::Starting;
        j.emitted = false;
        j.generation = j.generation.checked_add(1).context("generation overflow")?;
        j.cursor.matches.clear();
        j.cursor.poll_matches.clear();
        if j.delivery.is_some() {
            j.cursor.poll_position = None;
        }
        if let Some(badge) = j.cursor.badge.as_mut() {
            badge.rearm()?;
        }
        if let Some(requests) = &mut j.cursor.requests {
            requests.pending_without_message.clear();
            requests.messages_only = j.delivery.is_some();
        }
        j.cursor.ending = None;
        j.changed = now();
        j.worker = 0;
        j.retry = 0;
        j.attempts = 0;
        j.fault = None;
        j.runtime.failures = 0;
        j.runtime.codex_submission = None;
        if let Some(delivery) = &mut j.delivery
            && delivery.next_message(&mut j.cursor)
        {
            j.emitted = true;
            if j.target == Target::Wait {
                j.phase = Phase::Matched;
                j.reader = None;
                j.runtime.birth = None;
                j.runtime.bridge = false;
                j.runtime.unfiltered = false;
                self.save(j)?;
                dashboard::append(self, prior);
                return Ok(Rearm::Active);
            }
        }
        self.start(j)?;
        dashboard::append(self, prior);
        Ok(Rearm::Active)
    }
    pub(super) fn verify_arm(&self, id: &str) -> Result<()> {
        let j = self
            .wait(id, 110, true, None)
            .with_context(|| format!("watch {id} needs verification"))?;
        summary(&j)?;
        ensure!(
            j.phase != Phase::Retrying,
            "counter still reconnecting, check this generation with show before continuing"
        );
        ensure!(
            !matches!(
                j.phase,
                Phase::Failed | Phase::Uncertain | Phase::Expired | Phase::NeedsHost
            ),
            "watch not active"
        );
        Ok(())
    }
}
