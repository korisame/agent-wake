//! Native, read-only browser observations for a human return or an inbox
//! counter. Keep the original browser, window and tab. No browser script runs.
mod ax;
pub mod badge;
mod reader;
pub(crate) mod window;
pub use reader::Reader;

use agent_wake::{handoff::Handoff, process, sources::Cursor};
use anyhow::{Context, Result, ensure};
use ax::{Element, Observer};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(3);
const STABLE: Duration = Duration::from_millis(500);
const COALESCE: Duration = Duration::from_millis(100);

struct Shell {
    tab: Option<Element>,
    page: Option<Element>,
}
/// Walk native chrome only. Never follow an editable field, toolbar text,
/// other browser document, or the contents of an authentication sheet.
fn shell(window: &Element) -> Result<Shell> {
    window.short_timeout();
    ensure!(
        window.role().as_deref() == Some("AXWindow"),
        "window closed"
    );
    let mut stack = window.children()?;
    let mut selected = None;
    let mut page = None;
    let mut count = 0;
    let start = Instant::now();
    while let Some(el) = stack.pop() {
        count += 1;
        ensure!(
            count <= 1300 && start.elapsed() < LIMIT,
            "browser window too complex"
        );
        let Some(role) = el.role() else { continue };
        if role == "AXWebArea" {
            ensure!(page.replace(el).is_none(), "use one unsplit browser view");
        } else if el.chrome_tab(&role) == Some(true) {
            ensure!(selected.replace(el).is_none(), "ambiguous tab selection");
        } else if matches!(
            role.as_str(),
            "AXSplitGroup"
                | "AXGroup"
                | "AXTabGroup"
                | "AXToolbar"
                | "AXScrollArea"
                | "AXList"
                | "AXOpaqueProviderGroup"
                | "AXOutline"
                | "AXUnknown"
                | "AXLayoutArea"
        ) {
            stack.extend(el.children()?);
        }
    }
    Ok(Shell {
        tab: selected,
        page,
    })
}
#[derive(Default)]
struct View {
    ready: Option<Element>,
    pending: bool,
    enabled: Option<bool>,
    ambiguous: bool,
}
impl View {
    fn result(self) -> Option<Element> {
        self.ready
            .filter(|_| self.enabled == Some(true) && !self.pending && !self.ambiguous)
    }
}
fn inspect(page: &Element, rule: &Handoff) -> Result<View> {
    let start = Instant::now();
    let mut stack = page.children()?;
    let mut count = 0;
    let mut v = View::default();
    while let Some(el) = stack.pop() {
        count += 1;
        ensure!(
            count <= 4096 && start.elapsed() < LIMIT,
            "choose a smaller accessible page"
        );
        let Some(role) = el.role() else { continue };
        // Do not enter any frame, web child, editor, secure field or challenge.
        if matches!(
            role.as_str(),
            "AXWebArea"
                | "AXScrollArea"
                | "AXIframe"
                | "AXEmbeddedObject"
                | "AXTextField"
                | "AXTextArea"
                | "AXSecureTextField"
                | "AXComboBox"
                | "AXPasswordField"
                | "AXStaticText"
                | "AXImage"
                | "AXMenu"
                | "AXMenuItem"
        ) {
            continue;
        }
        if matches!(role.as_str(), "AXButton" | "AXLink" | "AXHeading") {
            if let Some((kind, name, enabled)) = el.public_label(&role) {
                if Some(&name) == rule.pending.as_ref() {
                    v.pending = true;
                }
                if kind == rule.role && name == rule.ready {
                    if v.ready.is_some() {
                        v.ambiguous = true
                    }
                    v.enabled = enabled;
                    v.ready = Some(el)
                }
            }
            continue;
        }
        stack.extend(el.children()?);
    }
    Ok(v)
}
struct Scope {
    window: Element,
    tab: Option<Element>,
    first: Element,
}
impl Scope {
    fn selection(pid: u32, origin: &str, path: Option<&str>, unique_window: bool) -> Result<Self> {
        let app = Element::app(pid)?;
        app.short_timeout();
        let windows = if unique_window {
            app.windows()?
        } else {
            vec![
                app.focused_window()
                    .context("select the intended browser window")?,
            ]
        };
        let mut result = None;
        let start = Instant::now();
        for window in windows {
            ensure!(start.elapsed() < LIMIT, "window selection timed out");
            // Safari can briefly include a standalone scroll area in AXWindows
            // while its address suggestions are visible. Never enter it.
            if unique_window && window.role().as_deref() == Some("AXScrollArea") {
                continue;
            }
            let Shell { tab, page } = shell(&window)?;
            let Some(first) = page else { continue };
            if first.origin().as_deref() != Some(origin)
                || path.is_some_and(|p| !first.matches_path(p))
            {
                continue;
            }
            ensure!(
                result.is_none(),
                "more than one window at this origin, select the right window"
            );
            result = Some(Self { window, tab, first });
        }
        result.context("no selected browser page at the exact initial origin")
    }
    fn key(&self) -> String {
        let pin = self.tab.as_ref().unwrap_or(&self.first);
        let selected = hex::encode(Sha256::digest(format!(
            "{}:{}:{}",
            self.window.id(),
            self.tab.is_some(),
            pin.id()
        )));
        format!("{}.{selected}", Self::window_key(&self.window))
    }
    fn window_key(window: &Element) -> String {
        hex::encode(Sha256::digest(format!("window:{}", window.id())))
    }
    /// After registration, look up the native window by identity. Never
    /// search a second browser window by site or assume it still has focus.
    fn pinned(pid: u32, cursor: &Cursor) -> Result<Self> {
        let (handle, _) = cursor.stamp.split_once('.').context("missing window pin")?;
        let app = Element::app(pid)?;
        app.short_timeout();
        let mut same = app
            .windows()?
            .into_iter()
            .filter(|w| Self::window_key(w) == handle);
        let window = same.next().context("original window unavailable")?;
        ensure!(same.next().is_none(), "ambiguous window pin");
        let Shell { tab, page } = shell(&window)?;
        let scope = Self {
            window,
            tab,
            first: page.context("original page unavailable")?,
        };
        ensure!(
            scope.key() == cursor.stamp,
            "original tab or document unavailable"
        );
        Ok(scope)
    }
    fn selected(&self) -> Result<Option<Element>> {
        let current = shell(&self.window)?;
        if let Some(tab) = &self.tab {
            ensure!(tab.role().is_some(), "the original tab closed");
            if current.tab.as_ref() != Some(tab) {
                return Ok(None);
            }
        } else {
            ensure!(
                current.page.as_ref() == Some(&self.first),
                "the original document changed"
            );
        }
        Ok(current.page)
    }
}
/// Retry only interrupted AX reads. A negative or an ambiguous match is
/// final. Never use a partial traversal as evidence that a control is gone.
fn complete_read<T>(mut read: impl FnMut() -> Result<T>) -> Result<T> {
    let began = Instant::now();
    for delay in [80, 180, 0] {
        ax::begin_read();
        let value = read();
        if ax::complete() {
            return value;
        }
        if delay == 0 || began.elapsed() >= LIMIT || !ax::authorized() {
            break;
        }
        std::thread::sleep(Duration::from_millis(delay));
    }
    anyhow::bail!("incomplete browser response, check the selected page")
}
pub fn preflight(rule: &Handoff, cursor: &mut Cursor) -> Result<serde_json::Value> {
    rule.validate()?;
    ensure!(
        cursor.position == i64::try_from(process::birth(rule.pid)?)?
            && cursor.binding == process::boot()?,
        "browser instance changed"
    );
    let scope =
        complete_read(|| Scope::selection(rule.pid, rule.start(), None, rule.unique_window))?;
    ax::begin_read();
    ensure!(!scope.first.busy(), "let the waiting page finish loading");
    let initial = inspect(&scope.first, rule)?;
    ensure!(
        scope.selected()?.as_ref() == Some(&scope.first)
            && scope.first.origin().as_deref() == Some(rule.start())
            && ax::complete(),
        "page changed during capture"
    );
    if rule.when_enabled {
        ensure!(
            !initial.ambiguous && initial.ready.is_some() && initial.enabled == Some(false),
            "expected one disabled button at registration"
        );
    } else {
        ensure!(
            initial.ready.is_none() || rule.origin != rule.start(),
            "ready control already present, check the page before waiting"
        );
    }
    ensure!(
        rule.pending.is_none() || initial.pending,
        "waiting control not present"
    );
    cursor.stamp = scope.key();
    let pin = if scope.tab.is_some() {
        "tab"
    } else {
        "document"
    };
    Ok(serde_json::json!({"ok":true,"state":"waiting","pin":pin,"observing":false}))
}

/// A signal may sit in a queue. Bind the new read to the original browser and
/// selection, and reject a stale result before consuming or acting on it.
pub fn verify(rule: &Handoff, cursor: &Cursor) -> Result<()> {
    rule.validate()?;
    ensure!(
        cursor.position == i64::try_from(process::birth(rule.pid)?)?
            && cursor.binding == process::boot()?,
        "browser instance changed"
    );
    complete_read(|| {
        let scope = Scope::pinned(rule.pid, cursor)?;
        ensure!(
            !scope.first.busy() && scope.first.origin().as_ref() == Some(&rule.origin),
            "original page unavailable"
        );
        ensure!(
            inspect(&scope.first, rule)?.result().is_some()
                && scope.selected()?.as_ref() == Some(&scope.first)
                && scope.first.origin().as_ref() == Some(&rule.origin)
                && !scope.first.busy(),
            "return no longer confirmed, review the original page"
        );
        Ok(())
    })
}

/// Live references never leave their creating thread. Cross-tab changes pause
/// inspection. If only a document can be pinned, a navigation ends the wait.
struct Bound {
    scope: Scope,
    _structure: Observer,
    _window: Observer,
    _tab: Option<Observer>,
    page: Option<(Element, Observer)>,
}
impl Bound {
    fn new(pid: u32, cursor: &Cursor) -> Result<Self> {
        ensure!(
            cursor.position == i64::try_from(process::birth(pid)?)?
                && cursor.binding == process::boot()?,
            "browser instance changed"
        );
        let scope = complete_read(|| Scope::pinned(pid, cursor))?;
        let window = Observer::subscribe(
            &scope.window,
            &[
                "AXTitleChanged",
                "AXUIElementDestroyed",
                "AXSelectedChildrenChanged",
                "AXLayoutChanged",
                "AXDocumentChanged",
            ],
        )?;
        // Chromium reports some top-level layout transitions only at the
        // application object. Ignore the notification payload entirely. Only
        // re-check the already pinned window and its original tab.
        let structure = Observer::subscribe(
            &Element::app(pid)?,
            &[
                "AXUIElementDestroyed",
                "AXLayoutComplete",
                "AXTitleChanged",
                "AXLoadComplete",
                "AXLayoutChanged",
                "AXSelectedChildrenChanged",
                "AXCreated",
            ],
        )?;
        let tab = scope
            .tab
            .as_ref()
            .map(|tab| {
                Observer::subscribe(
                    tab,
                    &[
                        "AXValueChanged",
                        "AXTitleChanged",
                        "AXUIElementDestroyed",
                        "AXSelectedChildrenChanged",
                    ],
                )
            })
            .transpose()?;
        Ok(Self {
            scope,
            _structure: structure,
            _window: window,
            _tab: tab,
            page: None,
        })
    }
    fn selected_page(&mut self, origin: &str) -> Result<Option<Element>> {
        ax::begin_read();
        let Some(page) = self.scope.selected()? else {
            self.page = None;
            return Ok(None);
        };
        if self.page.as_ref().is_none_or(|p| p.0 != page) {
            page.short_timeout();
            let obs = Observer::subscribe(
                &page,
                &[
                    "AXLayoutComplete",
                    "AXLayoutChanged",
                    "AXElementBusyChanged",
                    "AXLoadComplete",
                    "AXTitleChanged",
                    "AXUIElementDestroyed",
                    "AXLiveRegionChanged",
                    "AXSelectedChildrenChanged",
                ],
            )?;
            self.page = Some((page.clone(), obs));
        }
        if page.origin().as_deref() != Some(origin) || page.busy() {
            return Ok(None);
        }
        Ok(Some(page))
    }
    fn check(&mut self, rule: &Handoff) -> Result<Option<Element>> {
        let Some(page) = self.selected_page(&rule.origin)? else {
            return Ok(None);
        };
        let candidate = inspect(&page, rule)?.result();
        if candidate.is_some()
            && (page.origin().as_ref() != Some(&rule.origin)
                || self.scope.selected()?.as_ref() != Some(&page)
                || page.busy()
                || !ax::complete())
        {
            return Ok(None);
        }
        Ok(candidate)
    }
}
