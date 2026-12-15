//! Resolve a fixed watchdog executable even with an empty or untrusted PATH.
//! Keep installation, launchd, and isolated host observers on the same list.
use super::*;
use sha2::{Digest, Sha256};
use std::io::Read;

const CANDIDATES: &str = include_str!("../packaging/timeouts.txt");
const HELPER: &str = "agent-wake-timeout";

fn trusted(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    meta.is_file()
        && (meta.uid() == 0 || meta.uid() == uid)
        && meta.mode() & 0o022 == 0
        && meta.mode() & 0o111 != 0
}

fn resolve(candidate: &str) -> Option<PathBuf> {
    let path = Path::new(candidate).canonicalize().ok()?;
    let known = path == Path::new("/usr/bin/timeout")
        || ["/opt/homebrew", "/usr/local"].iter().any(|prefix| {
            path.strip_prefix(Path::new(prefix).join("Cellar/coreutils"))
                .is_ok_and(|rest| rest.components().count() == 3 && rest.ends_with("bin/gtimeout"))
        });
    (known && trusted(&path)).then_some(path)
}

fn pinned_file(path: &Path, cap: u64) -> Option<Vec<u8>> {
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let m = f.metadata().ok()?;
    // SAFETY: geteuid has no preconditions.
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o022 != 0
        || m.len() > cap
    {
        return None;
    }
    let mut data = Vec::new();
    f.take(cap + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 == m.len()).then_some(data)
}

fn installed(home: &Path) -> Option<PathBuf> {
    let relative = Path::new("Library/Application Support/Agent Wake");
    // Keep HOME's original spelling for the manifest. For example, macOS
    // puts temporary login fixtures under /var, an alias for /private/var.
    let state = home.canonicalize().ok()?.join(relative);
    let helper = state.join(HELPER);
    let m = state.symlink_metadata().ok()?;
    // SAFETY: geteuid has no preconditions.
    if !m.is_dir()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || state.canonicalize().ok()? != state
        || !trusted(&helper)
    {
        return None;
    }
    let hash = Sha256::digest(pinned_file(&helper, 8 * 1024 * 1024)?);
    let manifest = String::from_utf8(pinned_file(&state.join("install.sha256"), 8192)?).ok()?;
    let expected = format!(
        "{}  {}",
        hex::encode(hash),
        home.join(relative).join(HELPER).to_str()?
    );
    (manifest.lines().count() == 3 && manifest.lines().nth(2)? == expected).then_some(helper)
}

fn built(dir: &Path) -> Option<PathBuf> {
    let m = dir.symlink_metadata().ok()?;
    let helper = dir.join(HELPER);
    let binary = helper.symlink_metadata().ok()?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    (matches!(dir.file_name()?.to_str()?, "release" | "debug")
        && m.is_dir()
        && m.uid() == uid
        && m.mode() & 0o022 == 0
        && binary.is_file()
        && binary.uid() == uid
        && trusted(&helper))
    .then_some(helper)
}

fn bundled() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    if exe.ends_with(".local/bin/agent-wake") {
        let home = std::env::home_dir()?;
        return (exe == home.canonicalize().ok()?.join(".local/bin/agent-wake"))
            .then(|| installed(&home))?;
    }
    let dir = exe.parent()?;
    #[cfg(test)]
    let dir = if dir.ends_with("deps") {
        dir.parent()?
    } else {
        dir
    };
    built(dir)
}

pub(super) fn path() -> Result<PathBuf> {
    CANDIDATES
        .lines()
        .find_map(resolve)
        .or_else(bundled)
        .context(
            "missing trusted time limit helper. Build the full release or repair the installation",
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_pinned_private_helper_or_trusted_build_can_run() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = root.path();
        let state = home.join("Library/Application Support/Agent Wake");
        fs::create_dir_all(&state)?;
        fs::set_permissions(&state, fs::Permissions::from_mode(0o700))?;
        let helper = state.join(HELPER);
        fs::write(&helper, b"probe")?;
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700))?;
        ensure!(installed(home).is_none());
        let manifest = state.join("install.sha256");
        fs::write(
            &manifest,
            format!(
                "cli\nplist\n{}  {}\n",
                hex::encode(Sha256::digest(b"probe")),
                helper.display()
            ),
        )?;
        fs::set_permissions(&manifest, fs::Permissions::from_mode(0o600))?;
        ensure!(installed(home) == Some(helper.canonicalize()?));
        fs::set_permissions(&manifest, fs::Permissions::from_mode(0o666))?;
        ensure!(installed(home).is_none());
        fs::set_permissions(&manifest, fs::Permissions::from_mode(0o600))?;
        fs::write(&helper, b"local")?;
        ensure!(installed(home).is_none());
        let release = home.join("release");
        fs::create_dir(&release)?;
        fs::set_permissions(&release, fs::Permissions::from_mode(0o700))?;
        let compiled = release.join(HELPER);
        fs::rename(&helper, &compiled)?;
        fs::write(&compiled, b"probe")?;
        std::os::unix::fs::symlink(&compiled, &helper)?;
        ensure!(installed(home).is_none());
        ensure!(built(&release) == Some(compiled));
        fs::set_permissions(&release, fs::Permissions::from_mode(0o777))?;
        ensure!(built(&release).is_none());
        Ok(())
    }

    #[test]
    fn watchdog_matches_installer_without_path_lookup() -> Result<()> {
        let command = path()?;
        let exe = std::env::current_exe()?;
        let build = exe.parent().unwrap().parent().unwrap();
        if !build.ends_with("release") && command.ends_with(HELPER) {
            ensure!(command == build.join(HELPER));
            return Ok(());
        }
        let out = Command::new("/bin/sh")
            .arg("packaging/timeout.sh")
            .env_clear()
            .env("CARGO_TARGET_DIR", build.parent().unwrap())
            .env("PATH", "/nonexistent")
            .output()?;
        ensure!(out.status.success());
        assert_eq!(Path::new(std::str::from_utf8(&out.stdout)?.trim()), command);
        ensure!(
            Command::new(command)
                .args(["-k", "1", "3", "/usr/bin/true"])
                .status()?
                .success()
        );
        Ok(())
    }

    #[test]
    fn watchdog_rejects_substitutes_and_writable_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("timeout");
        fs::write(&file, "#!/bin/sh\nexit 0\n")?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
        assert!(!trusted(&file));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o777))?;
        assert!(!trusted(&file));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700))?;
        assert!(trusted(&file));
        assert!(resolve(file.to_str().unwrap()).is_none());
        Ok(())
    }
}
