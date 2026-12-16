//! One AX run loop in the short-lived per-watch host. The existing kqueue
//! receives only a terminal byte. It also watches stop, expiry and process exit.
use super::{Bound, COALESCE, Cursor, Element, Handoff, STABLE, ax};
use agent_wake::{events::Events, process};
use anyhow::{Result, bail, ensure};
use std::{
    io::{ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    thread,
    time::{Duration, Instant},
};
const LIVE: u8 = b'L';
const MATCH: u8 = b'M';

fn observe(mut signal: UnixStream, rule: Handoff, cursor: Cursor, ttl: Duration) -> Result<()> {
    let deadline = Instant::now() + ttl;
    let mut scope = Bound::new(rule.pid, &cursor, rule.codex_iab)?;
    let mut armed = false;
    let mut candidate: Option<(Element, Instant)> = None;
    let mut retries = 0;
    loop {
        // A tab switch can expose an incomplete AX tree for a fraction of a
        // second. Discard any previous candidate. Retain the same native pin
        // throughout, never select a replacement when the original closes.
        let visible = match scope.check(&rule) {
            Ok(view) if ax::complete() => {
                retries = 0;
                view
            }
            _ if retries < 3 && ax::authorized() && Instant::now() < deadline => {
                candidate = None;
                let pause = Duration::from_millis(150 << retries);
                retries += 1;
                ax::drain_burst(pause.min(deadline.saturating_duration_since(Instant::now())))?;
                continue;
            }
            _ => bail!("browser view lost"),
        };
        let time = Instant::now();
        if time >= deadline {
            return Ok(());
        }
        if !armed {
            signal.write_all(&[LIVE])?;
            armed = true;
        }
        let mut limit = match rule.reconcile_seconds {
            Some(n) => deadline.min(time + Duration::from_secs(n.into())),
            None => deadline,
        };
        if let Some(control) = visible {
            if candidate.as_ref().is_none_or(|(old, _)| *old != control) {
                candidate = Some((control, time + STABLE));
            }
            let stable = candidate.as_ref().unwrap().1;
            if time >= stable {
                drop(scope);
                signal.write_all(&[MATCH])?;
                return Ok(());
            }
            limit = limit.min(stable);
        } else {
            candidate = None
        }
        // The default only confirms a positive edge. Reconciliation is
        // explicit, local, inside this same observer and bounded by its TTL.
        if ax::wait_for_change(limit.saturating_duration_since(Instant::now()))? {
            ax::drain_burst(COALESCE.min(limit.saturating_duration_since(Instant::now())))?;
        }
    }
}
pub struct Reader(UnixStream, bool);
impl Reader {
    pub fn start(rule: &Handoff, cursor: &Cursor, ttl: Duration) -> Result<Self> {
        let (mut rx, tx) = UnixStream::pair()?;
        let (rule, cursor) = (rule.clone(), cursor.clone());
        thread::Builder::new()
            .name("Agent Wake · return".into())
            .spawn(move || {
                // EOF communicates any error without exporting page or AX data.
                let _ = observe(tx, rule, cursor, ttl);
            })?;
        rx.set_read_timeout(Some(Duration::from_secs(9)))?;
        let mut b = [0];
        rx.read_exact(&mut b)?;
        ensure!(b[0] == LIVE, "handoff unavailable");
        rx.set_nonblocking(true)?;
        Ok(Self(rx, false))
    }
    pub fn check(&mut self, rule: &Handoff, cursor: &Cursor, ev: &Events) -> Result<bool> {
        if self.1 {
            return Ok(true);
        }
        ev.readable(&self.0)?;
        ev.process(rule.pid as usize)?;
        ensure!(
            cursor.position == i64::try_from(process::birth(rule.pid)?)?,
            "browser changed"
        );
        let mut b = [0];
        match self.0.read(&mut b) {
            Ok(1) if b[0] == MATCH => {
                self.1 = true;
                Ok(true)
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                Ok(false)
            }
            _ => bail!("pinned view unavailable"),
        }
    }
}
