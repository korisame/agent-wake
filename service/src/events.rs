//! Single-use kqueue. Subscribe before taking the snapshot, including the parent
//! for atomic replacement. Keeping the handles open keeps each filter alive.
use anyhow::{Result, bail};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
    time::Duration,
};

pub struct Events {
    fd: OwnedFd,
    files: Vec<File>,
    paths: HashSet<PathBuf>,
}
impl Events {
    pub fn new() -> Result<Self> {
        // SAFETY: kqueue returns either -1 or a new descriptor owned by us.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: fd was created above and has no other owner.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: F_SETFD expects an integer flag on this live descriptor.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self {
            fd,
            files: vec![],
            paths: HashSet::new(),
        })
    }
    fn register(&self, id: usize, filter: i16, flags: u32) -> Result<()> {
        let e = libc::kevent {
            ident: id,
            filter,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: flags,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: one initialized change, no output, no timeout. The kernel copies the change.
        // EV_ADD is idempotent, so retry if a signal interrupts registration.
        loop {
            if unsafe {
                libc::kevent(
                    self.fd.as_raw_fd(),
                    &e,
                    1,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                )
            } == 0
            {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
    }
    pub fn watch(&mut self, path: &Path) -> Result<()> {
        if self.paths.contains(path) {
            return Ok(());
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_EVTONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)?;
        self.register(
            file.as_raw_fd() as _,
            libc::EVFILT_VNODE,
            libc::NOTE_WRITE
                | libc::NOTE_EXTEND
                | libc::NOTE_DELETE
                | libc::NOTE_RENAME
                | libc::NOTE_REVOKE
                | libc::NOTE_ATTRIB,
        )?;
        self.paths.insert(path.to_owned());
        self.files.push(file);
        Ok(())
    }
    pub fn optional(&mut self, path: &Path) -> Result<()> {
        self.watch(
            path.parent()
                .ok_or_else(|| anyhow::anyhow!("parent directory required"))?,
        )?;
        match self.watch(path) {
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .is_some_and(|x| x.kind() == io::ErrorKind::NotFound) =>
            {
                Ok(())
            }
            result => result,
        }
    }
    pub fn readable(&self, fd: &impl AsRawFd) -> Result<()> {
        self.register(fd.as_raw_fd() as usize, libc::EVFILT_READ, 0)
    }
    pub fn writable(&self, fd: &impl AsRawFd) -> Result<()> {
        self.register(fd.as_raw_fd() as usize, libc::EVFILT_WRITE, 0)
    }
    pub fn process(&self, pid: usize) -> Result<()> {
        self.register(pid, libc::EVFILT_PROC, libc::NOTE_EXIT)
    }
    /// Pair with an installed signal handler. This also covers a signal
    /// delivered after a cancellation check but before the blocking wait.
    pub fn cancellation(&self, signal: i32) -> Result<()> {
        if !matches!(signal, libc::SIGINT | libc::SIGTERM | libc::SIGHUP) {
            bail!("invalid cancellation signal");
        }
        self.register(signal as usize, libc::EVFILT_SIGNAL, 0)
    }
    pub fn wait(&self, limit: Duration) -> Result<bool> {
        let t = libc::timespec {
            tv_sec: limit.as_secs().min(i64::MAX as u64) as _,
            tv_nsec: limit.subsec_nanos() as _,
        };
        let mut out = std::mem::MaybeUninit::<libc::kevent>::uninit();
        // SAFETY: the initialized timeout and one writable output slot live through the call.
        let count = unsafe {
            libc::kevent(
                self.fd.as_raw_fd(),
                std::ptr::null(),
                0,
                out.as_mut_ptr(),
                1,
                &t,
            )
        };
        if count < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                return Ok(true);
            }
            return Err(e.into());
        }
        if count == 0 {
            return Ok(false);
        }
        // SAFETY: kevent returned one event into the supplied slot.
        if unsafe { out.assume_init() }.flags & libc::EV_ERROR != 0 {
            bail!("event subscription failed")
        }
        Ok(true)
    }
}
