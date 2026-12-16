//! Notify the listener when an in-process delivery exits, including cancellation
//! or panic. Each worker owns only the write half of a private socket pair.
//! EOF is durable even if the worker finishes before kqueue registration.
use super::{Events, Result};
use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::thread;

pub(super) struct Worker {
    pub session: String,
    done: UnixStream,
    handle: thread::JoinHandle<()>,
}
impl Worker {
    pub fn spawn(session: String, work: impl FnOnce() + Send + 'static) -> Result<Self> {
        let (done, signal) = UnixStream::pair()?;
        done.set_nonblocking(true)?;
        let handle = thread::Builder::new()
            .name("Agent Wake delivery".into())
            .spawn(move || {
                work();
                drop(signal);
            })?;
        Ok(Self {
            session,
            done,
            handle,
        })
    }
    pub fn running(&self, ev: &Events) -> Result<bool> {
        if self.handle.is_finished() {
            return Ok(false);
        }
        // Subscribe first so a close during the read cannot be lost.
        ev.readable(&self.done)?;
        let mut reader = &self.done;
        match reader.read(&mut [0u8]) {
            Ok(0) => Ok(false),
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
            {
                Ok(true)
            }
            Err(error) => Err(error.into()),
            Ok(_) => anyhow::bail!("unexpected delivery data"),
        }
    }
    pub fn join(self) {
        let _ = self.handle.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc::channel, time::Duration};

    #[test]
    fn completion_wakes_listener_even_if_nothing_writes_state() -> Result<()> {
        let (finish, pending) = channel();
        let worker = Worker::spawn("test".into(), move || {
            let _ = pending.recv();
        })?;
        let ev = Events::new()?;
        assert!(worker.running(&ev)?);
        assert!(!ev.wait(Duration::ZERO)?);
        finish.send(())?;
        assert!(ev.wait(Duration::from_secs(2))?);
        assert!(!worker.running(&Events::new()?)?);
        assert!(worker.handle.join().is_ok());
        Ok(())
    }
}
