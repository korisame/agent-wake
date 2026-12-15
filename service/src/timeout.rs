//! Time limit for noninteractive Agent Wake helpers on macOS without system timeout.
//! No daemon, saved commands, command strings, configuration or shell expansion.
use agent_wake::events::Events;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    io,
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Child, Command, ExitCode, ExitStatus},
    sync::atomic::{AtomicI32, Ordering},
    time::{Duration, Instant},
};

static INTERRUPT: AtomicI32 = AtomicI32::new(0);
const SIGNALS: [i32; 3] = [libc::SIGHUP, libc::SIGINT, libc::SIGTERM];
extern "C" fn interrupt(number: i32) {
    INTERRUPT.store(number, Ordering::Relaxed);
}

fn seconds(value: Option<OsString>, maximum: u64) -> Result<Duration> {
    let s = value.context("missing duration")?;
    let s = s.to_str().context("invalid duration")?;
    ensure!(s.bytes().all(|b| b.is_ascii_digit()), "invalid duration");
    let n: u64 = s.parse()?;
    ensure!((1..=maximum).contains(&n), "duration out of range");
    Ok(Duration::from_secs(n))
}

fn code(status: ExitStatus) -> u8 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)) as u8
}

// A private process group is created by spawn. We retain the unreaped leader
// until the last signal, so its PID cannot be assigned to an unrelated group.
fn stop_group(child: &mut Child, number: i32, grace: Duration) {
    let group = -(child.id() as libc::pid_t);
    if group >= -1 {
        return;
    }
    if !grace.is_zero() {
        // SAFETY: negative ID addresses only the child's group. Resume a
        // suspended child so it can respond. No reaper runs concurrently.
        unsafe {
            libc::kill(group, number);
            libc::kill(group, libc::SIGCONT);
        }
        std::thread::sleep(grace);
    }
    // SAFETY: the leader is still owned here, even if it already exited.
    unsafe {
        libc::kill(group, libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

// On macOS the kernel can remove a process from EVFILT_PROC lookup before
// its exit status is visible to waitpid(WNOHANG). Only the direct, unreaped
// child belongs to this launcher. ESRCH lets us finish reaping that child.
// Other registration errors still require normal bounded cleanup.
fn registration_failed(child: &mut Child, err: anyhow::Error) -> Result<u8> {
    if err
        .downcast_ref::<io::Error>()
        .is_some_and(|e| e.raw_os_error() == Some(libc::ESRCH))
    {
        return Ok(code(child.wait()?));
    }
    Err(err)
}

fn supervise(child: &mut Child, limit: Instant, grace: Duration) -> Result<u8> {
    loop {
        let events = Events::new()?;
        for n in SIGNALS {
            events.cancellation(n)?;
        }
        // A fast command may have already exited before EVFILT_PROC. Always
        // check its status after subscribing, even if the kernel reports ESRCH.
        let registered = events.process(child.id() as usize);
        if let Some(status) = child.try_wait()? {
            return Ok(code(status));
        }
        if let Err(err) = registered {
            return registration_failed(child, err);
        }
        let signal = INTERRUPT.load(Ordering::Relaxed);
        let remaining = limit.saturating_duration_since(Instant::now());
        if signal != 0 || remaining.is_zero() {
            let n = if signal == 0 { libc::SIGTERM } else { signal };
            stop_group(child, n, grace);
            return Ok(if signal == 0 {
                124
            } else {
                (128 + signal) as u8
            });
        }
        events.wait(remaining)?;
    }
}

fn run() -> Result<u8> {
    let mut args = std::env::args_os().skip(1).peekable();
    let grace = if args.next_if(|x| x == "-k").is_some() {
        seconds(args.next(), 60)?
    } else {
        Duration::from_secs(1)
    };
    let timeout = seconds(args.next(), 86400)?;
    let program = args.next().context("missing program")?;
    ensure!(!program.is_empty(), "missing program");
    for n in SIGNALS.into_iter().chain([libc::SIGCHLD]) {
        let handler = if n == libc::SIGCHLD {
            libc::SIG_DFL
        } else {
            interrupt as *const () as libc::sighandler_t
        };
        // SAFETY: single-threaded launcher. Establish ordinary wait semantics
        // even when the parent had ignored SIGCHLD. Only atomic stores in the handler.
        ensure!(
            unsafe { libc::signal(n, handler) } != libc::SIG_ERR,
            "signal setup"
        );
    }
    let end = Instant::now() + timeout;
    let mut child = match Command::new(program).args(args).process_group(0).spawn() {
        Ok(child) => child,
        Err(e) => {
            return Ok(if e.kind() == io::ErrorKind::NotFound {
                127
            } else {
                126
            });
        }
    };
    let result = supervise(&mut child, end, grace);
    if result.is_err() {
        stop_group(&mut child, libc::SIGKILL, Duration::ZERO);
    }
    result
}

fn main() -> ExitCode {
    match run() {
        Ok(n) => ExitCode::from(n),
        Err(_) => {
            eprintln!("Agent Wake time limit failed. Use [-k GRACE] SECONDS PROGRAM [ARG ...]");
            ExitCode::from(125)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_an_already_exiting_child_can_skip_registration() -> Result<()> {
        let mut child = Command::new("/bin/sh").args(["-c", "exit 37"]).spawn()?;
        let error = |n| io::Error::from_raw_os_error(n).into();
        let denied = registration_failed(&mut child, error(libc::EPERM));
        let result = registration_failed(&mut child, error(libc::ESRCH))?;
        assert!(denied.is_err());
        assert_eq!(result, 37);
        Ok(())
    }
}
