//! Only the local, fixed-purpose Mail reader uses this private channel.
use crate::sources::{Cursor, Source};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    time::Duration,
};
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub source: Source,
    pub cursor: Cursor,
    pub since: i64,
}

#[derive(Serialize, Deserialize)]
pub enum Reply {
    Ready,
    ReadyLabels,
    ReadyQuiet,
    Snapshot { cursor: Box<Cursor>, hit: bool },
    Denied,
    Unavailable,
}
const MAX: usize = 262144;

pub fn send(stream: &mut UnixStream, message: &impl Serialize) -> Result<()> {
    let buf = serde_json::to_vec(message)?;
    ensure!(buf.len() <= MAX, "oversized local packet");
    stream.write_all(&(buf.len() as u32).to_be_bytes())?;
    stream.write_all(&buf)?;
    Ok(())
}
pub fn receive<T: DeserializeOwned>(stream: &mut UnixStream) -> Result<T> {
    let mut prefix = [0; 4];
    stream.read_exact(&mut prefix)?;
    let len = u32::from_be_bytes(prefix) as usize;
    ensure!(len > 0 && len <= MAX, "invalid local packet size");
    let mut buf = vec![0; len];
    stream.read_exact(&mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}
pub fn process_path(pid: i32) -> Result<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = [0u8; 4096];
    // SAFETY: proc_pidpath writes at most the specified size to our live buffer.
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    ensure!(n > 0 && (n as usize) < buf.len(), "missing peer process");
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(
        &buf[..n as usize],
    )))
}
pub fn identify(stream: &UnixStream, expected: &Path) -> Result<i32> {
    let mut pid = 0i32;
    let mut size = std::mem::size_of::<i32>() as libc::socklen_t;
    let mut uid = 0;
    let mut gid = 0;
    let fd = stream.as_raw_fd();
    // SAFETY: the connected Unix socket and all typed out parameters are live.
    unsafe {
        ensure!(
            libc::getpeereid(fd, &mut uid, &mut gid) == 0 && uid == libc::geteuid(),
            "unexpected local user"
        );
        ensure!(
            libc::getsockopt(
                fd,
                libc::SOL_LOCAL,
                libc::LOCAL_PEERPID,
                (&mut pid as *mut i32).cast(),
                &mut size
            ) == 0
                && size == std::mem::size_of::<i32>() as u32
                && pid > 1,
            "missing peer PID"
        );
    }
    ensure!(
        process_path(pid)? == expected && expected.symlink_metadata()?.is_file(),
        "unexpected peer executable"
    );
    stream.set_read_timeout(Some(Duration::from_secs(8)))?;
    stream.set_write_timeout(Some(Duration::from_secs(8)))?;
    Ok(pid)
}
pub fn reader(home: &Path) -> PathBuf {
    home.join("Applications/Agent Wake Mail Reader.app")
}
pub const COMPONENT: &str = "Contents/MacOS/agent-wake-mail-reader";
pub fn ready(stream: &UnixStream) -> Result<bool> {
    let mut p = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: p contains one valid descriptor, timeout zero checks readiness.
    let result = unsafe { libc::poll(&mut p, 1, 0) };
    if result < 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            return Ok(false);
        }
        return Err(err.into());
    }
    Ok(result > 0)
}
