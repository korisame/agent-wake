//! Bind events to one process instance. A departure says nothing about exit status.
use crate::{events::Events, sources::Cursor};
use anyhow::{Result, bail, ensure};
use std::{io, sync::OnceLock};
use uuid::Uuid;
pub fn boot() -> Result<&'static str> {
    static ID: OnceLock<String> = OnceLock::new();
    if let Some(id) = ID.get() {
        return Ok(id);
    }
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    // SAFETY: fixed read-only sysctl, valid output buffer and length, no input.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    ensure!(
        result == 0 && (1..=buf.len()).contains(&len),
        "missing macOS boot identifier"
    );
    let id = Uuid::parse_str(std::str::from_utf8(&buf[..len])?.trim_end_matches('\0'))?.to_string();
    Ok(ID.get_or_init(|| id))
}
#[derive(Debug, PartialEq, Eq)]
enum Process {
    Running { owner: u32, start: u64 },
    Gone,
    Foreign,
}
fn classify_lookup_error(error: io::Error) -> Result<Process> {
    match error.raw_os_error() {
        Some(libc::ESRCH) => Ok(Process::Gone),
        Some(libc::EPERM) => Ok(Process::Foreign),
        _ => Err(error.into()),
    }
}
fn lookup(pid: u32) -> Result<Process> {
    ensure!(pid > 1 && pid <= i32::MAX as u32, "invalid PID");
    let mut out = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: the kernel receives a buffer sized for PROC_PIDTBSDINFO.
    let read = unsafe {
        libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            out.as_mut_ptr().cast(),
            size,
        )
    };
    if read <= 0 {
        return classify_lookup_error(io::Error::last_os_error());
    }
    ensure!(read == size, "unexpected process info size");
    // SAFETY: exactly one complete structure was written.
    let meta = unsafe { out.assume_init() };
    ensure!(meta.pbi_pid == pid, "process changed");
    if meta.pbi_status == libc::SZOMB {
        return Ok(Process::Gone);
    }
    Ok(Process::Running {
        owner: meta.pbi_uid,
        start: meta.pbi_start_tvsec * 1_000_000 + meta.pbi_start_tvusec,
    })
}
pub fn birth(pid: u32) -> Result<u64> {
    match lookup(pid)? {
        Process::Running { owner, start } => {
            // SAFETY: geteuid has no preconditions.
            ensure!(
                owner == unsafe { libc::geteuid() },
                "process belongs to another user"
            );
            Ok(start)
        }
        Process::Foreign => bail!("process belongs to another user"),
        Process::Gone => bail!("process no longer running"),
    }
}
pub(crate) fn snapshot(pid: u32) -> Result<Cursor> {
    ensure!(
        pid != std::process::id(),
        "cannot watch this registration process"
    );
    Ok(Cursor {
        position: i64::try_from(birth(pid)?)?,
        binding: boot()?.into(),
        ..Default::default()
    })
}
pub(crate) fn departed(pid: u32, c: &Cursor) -> Result<bool> {
    ensure!(
        c.position > 0 && !c.binding.is_empty(),
        "missing process identity"
    );
    if c.binding != boot()? {
        return Ok(true);
    }
    match lookup(pid)? {
        Process::Gone | Process::Foreign => Ok(true),
        Process::Running { owner, start } => {
            // SAFETY: geteuid has no preconditions.
            Ok(owner != unsafe { libc::geteuid() } || start != c.position as u64)
        }
    }
}
pub(crate) fn subscribe(pid: u32, cur: &Cursor, events: &Events) -> Result<()> {
    if !departed(pid, cur)?
        && let Err(e) = events.process(pid as usize)
        && !departed(pid, cur)?
    {
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eperm_is_foreign_and_departed_while_birth_rejects_it() -> Result<()> {
        assert_eq!(
            classify_lookup_error(io::Error::from_raw_os_error(libc::ESRCH))?,
            Process::Gone
        );
        assert_eq!(
            classify_lookup_error(io::Error::from_raw_os_error(libc::EPERM))?,
            Process::Foreign
        );
        assert!(classify_lookup_error(io::Error::from_raw_os_error(libc::EINVAL)).is_err());

        let me = std::process::id();
        let my_birth = birth(me)?;
        let cur = Cursor {
            position: i64::try_from(my_birth)?,
            binding: boot()?.into(),
            ..Default::default()
        };
        assert!(!departed(me, &cur)?);

        let mut wrong_birth = cur.clone();
        wrong_birth.position += 1;
        assert!(departed(me, &wrong_birth)?);

        let mut wrong_boot = cur.clone();
        wrong_boot.binding = Uuid::new_v4().to_string();
        assert!(departed(me, &wrong_boot)?);

        // Exited child reports departed == Ok(true) and birth == Err.
        let mut child = std::process::Command::new("/usr/bin/true").spawn()?;
        let child_pid = child.id();
        assert!(child.wait()?.success());
        assert!(departed(child_pid, &cur)?);
        assert!(birth(child_pid).is_err());

        // Find a live root-owned process (pid > 1) and verify birth() rejects
        // foreign PIDs while departed() treats PID reuse by another user as gone.
        let out = std::process::Command::new("/bin/ps")
            .args(["-axo", "pid=,uid="])
            .output()?;
        assert!(out.status.success());
        let foreign = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                let pid = parts.next()?.parse::<u32>().ok()?;
                let uid = parts.next()?.parse::<u32>().ok()?;
                // SAFETY: geteuid has no preconditions.
                (pid > 1 && uid != unsafe { libc::geteuid() }).then_some(pid)
            })
            .next();
        if let Some(pid) = foreign {
            assert!(birth(pid).is_err(), "birth() must reject foreign PID {pid}");
            assert!(
                departed(pid, &cur)?,
                "departed() must treat foreign PID {pid} as departed"
            );
        }
        Ok(())
    }
}
