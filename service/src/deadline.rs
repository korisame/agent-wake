//! Resolve a fixed watchdog executable even with an empty or untrusted PATH.
//! Keep installation, launchd, and isolated host observers on the same list.
use super::*;

const CANDIDATES: &str = include_str!("../packaging/timeouts.txt");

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

pub(super) fn path() -> Result<PathBuf> {
    CANDIDATES.lines().find_map(resolve).context(
        "missing trusted timeout. On macOS without /usr/bin/timeout run brew install coreutils",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_matches_installer_without_path_lookup() -> Result<()> {
        let command = path()?;
        let out = Command::new("/bin/sh")
            .arg("packaging/timeout.sh")
            .env_clear()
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
    fn watchdog_preserves_piped_input() -> Result<()> {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = Command::new("/bin/sh")
            .args(["packaging/timeout.sh", "5", "/bin/cat"])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let expected = b"local sample\n\0second record";
        child.stdin.take().unwrap().write_all(expected)?;
        let output = child.wait_with_output()?;
        ensure!(output.status.success() && output.stdout == expected);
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
