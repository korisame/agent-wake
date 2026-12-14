//! A local counter is a hint to reopen the inbox. Read only the requested
//! public control role and optional page title. Never query cookies,
//! requests or input values.
use super::{Bound, Cursor, Element, LIMIT, Observer, STABLE, Scope, ax, complete_read};
use agent_wake::{
    events::Events,
    process,
    sources::Source,
    web_badge::{Reading, WebBadge},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    sync::mpsc::{Receiver, SyncSender, sync_channel},
    thread,
    time::{Duration, Instant},
};

/// Walk containers only. A nested document, other control, editor or link
/// is never a reason to traverse its contents or request text values.
fn counter(page: &Element, rule: &WebBadge) -> Result<Option<(Element, u32)>> {
    if rule.title_label.is_some()
        && let Some(n) = page.badge_count(rule)
    {
        return Ok(Some((page.clone(), n)));
    }
    let start = Instant::now();
    let mut stack = page.children()?;
    let mut seen = None;
    let mut nodes = 0;
    while let Some(el) = stack.pop() {
        nodes += 1;
        ensure!(
            nodes <= 4096 && start.elapsed() < LIMIT,
            "counter page too complex"
        );
        let Some(role) = el.role() else { continue };
        if rule.role.accepts(&role) {
            if let Some(n) = el.badge_count(rule) {
                if seen.is_some() {
                    return Ok(None);
                }
                seen = Some((el, n));
            }
        } else if matches!(
            role.as_str(),
            "AXGroup"
                | "AXList"
                | "AXListItem"
                | "AXTabGroup"
                | "AXToolbar"
                | "AXSection"
                | "AXGenericElement"
        ) {
            stack.extend(el.children()?);
        }
    }
    Ok(seen)
}

struct Control {
    node: Element,
    page: Element,
    _events: Option<Observer>,
}
impl Control {
    fn current(&self, rule: &WebBadge) -> Option<u32> {
        if self.node != self.page
            && rule.title_label.is_some()
            && let Some(n) = self.page.badge_count(rule)
        {
            return Some(n);
        }
        let count = self.node.badge_count(rule)?;
        if count == 0
            && self.node != self.page
            && rule.zero_on_bare_link
            && !self.page.confirms_empty_link(rule)
        {
            return None;
        }
        Some(count)
    }
}
struct View {
    bound: Bound,
    control: Option<Control>,
}
impl View {
    fn new(rule: &WebBadge, cursor: &Cursor) -> Result<Self> {
        Ok(Self {
            bound: Bound::new(rule.pid, cursor)?,
            control: None,
        })
    }
    fn read(&mut self, rule: &WebBadge, last: Option<u32>) -> Result<Option<u32>> {
        ax::begin_read();
        // Some sites constantly animate their title. An unchanged control
        // may suppress a scan, but only a full new selection can move state.
        if let (Some(prior), Some(control), Some(tab)) =
            (last, &self.control, &self.bound.scope.tab)
            && tab.role().is_some_and(|r| tab.chrome_tab(&r) == Some(true))
            && control.page.origin().as_ref() == Some(&rule.origin)
            && control.page.matches_path(&rule.path)
            && !control.page.busy()
            && control.current(rule) == Some(prior)
            && ax::complete()
        {
            return Ok(last);
        }
        let Some(page) = self.bound.selected_page(&rule.origin)? else {
            self.control = None;
            return Ok(None);
        };
        if !page.matches_path(&rule.path) {
            self.control = None;
            return Ok(None);
        }
        let Some((node, n)) = counter(&page, rule)? else {
            self.control = None;
            return Ok(None);
        };
        if self
            .control
            .as_ref()
            .is_none_or(|c| c.node != node || c.page != page)
        {
            // Bound already subscribes to changes of the top-level page.
            let events = (node != page)
                .then(|| {
                    Observer::subscribe(
                        &node,
                        &[
                            "AXValueChanged",
                            "AXTitleChanged",
                            "AXDescriptionChanged",
                            "AXLiveRegionChanged",
                            "AXUIElementDestroyed",
                            "AXLayoutChanged",
                        ],
                    )
                })
                .transpose()?;
            self.control = Some(Control {
                node: node.clone(),
                page: page.clone(),
                _events: events,
            });
        }
        if self.control.as_ref().and_then(|c| c.current(rule)) != Some(n)
            || self.bound.scope.selected()?.as_ref() != Some(&page)
            || page.origin().as_ref() != Some(&rule.origin)
            || !page.matches_path(&rule.path)
            || page.busy()
        {
            return Ok(None);
        }
        Ok(Some(n))
    }
}

pub fn can_recover(pid: u32, cursor: &Cursor) -> bool {
    ax::authorized()
        && process::boot().is_ok_and(|b| b == cursor.binding)
        && process::birth(pid).is_ok_and(|t| i64::try_from(t).ok() == Some(cursor.position))
}

pub fn preflight(rule: &WebBadge, cursor: &mut Cursor) -> Result<serde_json::Value> {
    rule.validate()?;
    let scope = complete_read(|| {
        Scope::selection(rule.pid, &rule.origin, Some(&rule.path), rule.unique_window)
    })?;
    cursor.stamp = scope.key();
    let mut view = View::new(rule, cursor)?;
    let mut read = || {
        complete_read(|| view.read(rule, None))?
            .context("select one available public counter on the exact page")
    };
    let n = read()?;
    ax::drain_burst(STABLE)?;
    ensure!(
        n == read()?,
        "counter changed, check the inbox before arming"
    );
    cursor.badge = Some(Reading::initial(n));
    let pin = if scope.tab.is_some() {
        "tab"
    } else {
        "document"
    };
    Ok(serde_json::json!({"ok":true,"pin":pin,"count":n,"observing":false}))
}

// Confirm increases before waking and let a temporary loading zero settle
// before lowering the baseline.
#[derive(Default)]
struct Stability(Option<(u32, Instant)>);
impl Stability {
    fn wait(&mut self, baseline: u32, value: Option<u32>, now: Instant) -> Option<Instant> {
        let Some(n) = value.filter(|&n| n != baseline) else {
            self.0 = None;
            return None;
        };
        if self.0.is_none_or(|(v, _)| v != n) {
            let settle = if n > baseline {
                STABLE
            } else {
                Duration::from_secs(2)
            };
            self.0 = Some((n, now + settle));
        }
        self.0.map(|(_, at)| at).filter(|&at| at > now)
    }
}

fn observe(
    mut wake: UnixStream,
    tx: SyncSender<Option<u32>>,
    source: Source,
    cursor: Cursor,
    ttl: Duration,
) -> Result<()> {
    let deadline = Instant::now() + ttl;
    // Keep the accessibility objects on their own run loop. Both readers
    // share the same stability and duplicate suppression rules.
    let mut read: Box<dyn FnMut(Option<u32>) -> Result<Option<u32>>> = match source {
        Source::WebBadge(rule) => {
            let mut view = View::new(&rule, &cursor)?;
            Box::new(move |last| {
                let result = view.read(&rule, last);
                if result.is_err() || !ax::complete() {
                    view.control = None;
                }
                result
            })
        }
        Source::WindowBadge(rule) => {
            let view = super::window::View::new(&rule, &cursor)?;
            Box::new(move |_| view.read(&rule))
        }
        _ => bail!("missing counter source"),
    };
    let mut baseline = cursor.badge.context("counter cursor missing")?.count;
    let mut published = None;
    let mut candidate = Stability::default();
    let mut after_bind = None;
    let mut retries = 0;
    loop {
        // A browser can change a label while registering or rebuilding its
        // accessibility tree without delivering a notification. Do one full
        // validation after the new binding settles, including on rearm.
        // An unchanged value never schedules another validation.
        let last = if after_bind.is_some_and(|at| Instant::now() >= at) {
            after_bind = None;
            None
        } else {
            published.flatten()
        };
        let value = match read(last) {
            Ok(x) if ax::complete() => {
                retries = 0;
                x
            }
            _ if retries < 3 && ax::authorized() && Instant::now() < deadline => {
                candidate = Stability::default();
                let pause = Duration::from_millis(150 << retries);
                retries += 1;
                ax::drain_burst(pause.min(deadline.saturating_duration_since(Instant::now())))?;
                continue;
            }
            _ => bail!("counter view lost"),
        };
        let now = Instant::now();
        if now >= deadline {
            return Ok(());
        }
        let mut limit = deadline;
        if let Some(at) = candidate.wait(baseline, value, now) {
            limit = limit.min(at);
        } else if published != Some(value) {
            if published.flatten().is_none() && value.is_some() {
                after_bind = Some(now + Duration::from_secs(2));
            }
            tx.send(value)?;
            wake.write_all(&[1])?;
            published = Some(value);
            if let Some(n) = value {
                if n > baseline {
                    return Ok(());
                }
                baseline = n;
            }
        }
        if let Some(at) = after_bind {
            limit = limit.min(at);
        }
        if ax::wait_for_change(limit.saturating_duration_since(Instant::now()))? {
            let burst = Duration::from_millis(350);
            ax::drain_burst(burst.min(limit.saturating_duration_since(Instant::now())))?;
        }
    }
}

/// Only a validated count or an explicit pause can cross the reader boundary.
/// The byte stream integrates the typed channel and EOF with the host kqueue.
pub struct Reader {
    wake: UnixStream,
    values: Receiver<Option<u32>>,
    latest: Option<u32>,
    pending: bool,
}
impl Reader {
    pub fn start(source: &Source, cursor: &Cursor, ttl: Duration) -> Result<Self> {
        let (mut wake, tx) = UnixStream::pair()?;
        let (sender, values) = sync_channel(2);
        let (source, cursor) = (source.clone(), cursor.clone());
        thread::Builder::new()
            .name("Agent Wake · counter".into())
            .spawn(move || {
                let _ = observe(tx, sender, source, cursor, ttl);
            })?;
        wake.set_read_timeout(Some(Duration::from_secs(12)))?;
        wake.read_exact(&mut [0])?;
        let latest = values.try_recv()?;
        wake.set_nonblocking(true)?;
        Ok(Self {
            wake,
            values,
            latest,
            pending: true,
        })
    }
    pub fn check(&mut self, pid: u32, cursor: &mut Cursor, ev: &Events) -> Result<bool> {
        ev.readable(&self.wake)?;
        ev.process(pid as usize)?;
        ensure!(
            cursor.position == i64::try_from(process::birth(pid)?)?,
            "application changed"
        );
        let state = cursor.badge.as_mut().context("missing counter")?;
        if !self.pending {
            match self.wake.read(&mut [0]) {
                Ok(1) => self.latest = self.values.try_recv()?,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                _ => bail!("counter reader disconnected"),
            }
        }
        self.pending = state.observe(self.latest);
        Ok(self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_short_spikes_coalesce_bursts_and_delay_resets() {
        let t = Instant::now();
        let mut s = Stability::default();
        assert_eq!(s.wait(3, Some(4), t), Some(t + STABLE));
        assert_eq!(s.wait(3, None, t), None);
        assert_eq!(s.wait(3, Some(3), t), None);
        let second = t + STABLE;
        assert_eq!(s.wait(3, Some(4), second), Some(second + STABLE));
        let third = second + Duration::from_millis(200);
        assert_eq!(s.wait(3, Some(8), third), Some(third + STABLE));
        assert_eq!(s.wait(3, Some(8), third + STABLE), None);
        assert_eq!(
            s.wait(8, Some(0), third),
            Some(third + Duration::from_secs(2))
        );
        assert_eq!(s.wait(8, Some(8), third + STABLE), None);
    }
}
