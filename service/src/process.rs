//! Bind events to one process instance. A departure says nothing about exit status.
use crate::{events::Events, sources::Cursor};
use anyhow::{Context, Result, ensure};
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
fn lookup(pid: u32) -> Result<Option<(u32, u64)>> {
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
    if read != size {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(None);
        }
        return Err(error.into());
    }
    // SAFETY: exactly one complete structure was written.
    let meta = unsafe { out.assume_init() };
    ensure!(meta.pbi_pid == pid, "process changed");
    if meta.pbi_status == libc::SZOMB {
        return Ok(None);
    }
    Ok(Some((
        meta.pbi_uid,
        meta.pbi_start_tvsec * 1_000_000 + meta.pbi_start_tvusec,
    )))
}
pub fn birth(pid: u32) -> Result<u64> {
    let (owner, start) = lookup(pid)?.context("process no longer running")?;
    // SAFETY: geteuid has no preconditions.
    ensure!(
        owner == unsafe { libc::geteuid() },
        "process belongs to another user"
    );
    Ok(start)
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
    let Some((owner, start)) = lookup(pid)? else {
        return Ok(true);
    };
    // SAFETY: geteuid has no preconditions.
    Ok(owner != unsafe { libc::geteuid() } || start != c.position as u64)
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
