//! App-wide hints based only on the public title of one native window.
//! Never inspect a chat list, a notification preview or a text control.
use super::{Cursor, Element, LIMIT, Observer, STABLE, ax, complete_read};
use agent_wake::web_badge::{Reading, WindowBadge};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::time::Instant;

fn stamp(window: &Element) -> String {
    hex::encode(Sha256::digest(format!("window-v1/{}", window.id())))
}

pub(super) struct View {
    window: Element,
    _title: Observer,
    _close: Option<Observer>,
}

impl View {
    pub(super) fn new(rule: &WindowBadge, cursor: &Cursor) -> Result<Self> {
        rule.validate()?;
        ensure!(
            super::badge::can_recover(rule.pid, cursor),
            "application changed"
        );
        let app = Element::app(rule.pid)?;
        app.short_timeout();
        let window = complete_read(|| {
            let start = Instant::now();
            let mut chosen = None;
            for window in app.windows()? {
                ensure!(start.elapsed() < LIMIT, "app window selection timed out");
                window.short_timeout();
                let selected = if cursor.stamp.is_empty() {
                    window.window_count(rule).is_some()
                } else {
                    stamp(&window) == cursor.stamp && window.role().as_deref() == Some("AXWindow")
                };
                if selected {
                    ensure!(chosen.is_none(), "app window is ambiguous");
                    chosen = Some(window);
                }
            }
            chosen.context("select one app window with the exact public title")
        })?;
        // Accepting only window-destroyed would give a false readiness signal.
        let title = Observer::subscribe(&window, &["AXTitleChanged"])?;
        let close = Observer::subscribe(&window, &["AXUIElementDestroyed"]).ok();
        Ok(Self {
            window,
            _title: title,
            _close: close,
        })
    }

    pub(super) fn read(&self, rule: &WindowBadge) -> Result<Option<u32>> {
        ax::begin_read();
        ensure!(
            self.window.role().as_deref() == Some("AXWindow"),
            "app window unavailable"
        );
        Ok(self.window.window_count(rule))
    }
}

pub(crate) fn preflight(rule: &WindowBadge, cursor: &mut Cursor) -> Result<()> {
    let view = View::new(rule, cursor)?;
    let n = complete_read(|| view.read(rule))?.context("public app counter unavailable")?;
    ax::drain_burst(STABLE)?;
    ensure!(
        complete_read(|| view.read(rule))? == Some(n)
            && super::badge::can_recover(rule.pid, cursor),
        "app counter changed before arming"
    );
    cursor.stamp = stamp(&view.window);
    cursor.badge = Some(Reading::initial(n));
    Ok(())
}
