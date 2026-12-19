//! Native, read-only browser observations for a human return or an inbox
//! counter. Keep the original browser, window and tab. No browser script runs.
mod ax;
pub mod badge;
mod iab;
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

fn read_ready_byte(stream: &mut std::os::unix::net::UnixStream, timeout: Duration) -> Result<u8> {
    use std::io::{ErrorKind, Read};
    stream.set_nonblocking(true)?;
    let deadline = Instant::now() + timeout;
    let mut byte = [0u8];
    loop {
        let ev = agent_wake::events::Events::new()?;
        ev.cancellation(libc::SIGTERM)?;
        ev.cancellation(libc::SIGINT)?;
        ev.cancellation(libc::SIGHUP)?;
        ev.readable(stream)?;
        ensure!(
            !crate::listener::stopping() && !crate::listen::interrupted(),
            "stopping"
        );
        match stream.read(&mut byte) {
            Ok(1) => return Ok(byte[0]),
            Ok(0) => anyhow::bail!("reader disconnected"),
            Ok(_) => unreachable!(),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                ensure!(
                    !remaining.is_zero() && ev.wait(remaining)?,
                    "reader startup timeout"
                );
            }
            Err(e) => return Err(e.into()),
        }
    }
}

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
    mount: Option<iab::Mount>,
    web_app_window: bool,
}
impl Scope {
    fn views(window: &Element, codex_iab: bool) -> Result<Vec<Self>> {
        let Shell { tab, page } = shell(window)?;
        let Some(first) = page else {
            return Ok(Vec::new());
        };
        if codex_iab {
            return iab::views(window, first);
        }
        Ok(vec![Self {
            window: window.clone(),
            tab,
            first,
            mount: None,
            web_app_window: false,
        }])
    }
    // Safari web apps have no tab in their Accessibility tree. A redirect
    // replaces the document, but the original, dedicated window persists.
    // Never broaden a normal browser's document pin to a window pin.
    fn allow_navigation(&mut self, pid: u32) -> Result<()> {
        if self.tab.is_none() {
            let exe = agent_wake::ipc::process_path(i32::try_from(pid)?)?;
            ensure!(
                matches!(
                    exe.to_str(),
                    Some(
                        "/System/Library/CoreServices/Web App.app/Contents/MacOS/Web App"
                            | "/System/Volumes/Preboot/Cryptexes/App/System/Library/CoreServices/Web App.app/Contents/MacOS/Web App"
                    )
                ),
                "sign-in monitoring needs an identifiable tab or a dedicated Safari web app"
            );
            self.web_app_window = true;
        }
        Ok(())
    }
    fn selection(
        pid: u32,
        origin: &str,
        path: Option<&str>,
        unique_window: bool,
        codex_iab: bool,
        login_origin: Option<&str>,
    ) -> Result<Self> {
        if codex_iab {
            Handoff::check_desktop(pid)?;
        }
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
            for mut view in Self::views(&window, codex_iab)? {
                let Some(site) = view.first.origin() else {
                    continue;
                };
                let inbox = site == origin && path.is_none_or(|p| view.first.matches_path(p));
                if !inbox && Some(site.as_str()) != login_origin {
                    continue;
                }
                if login_origin.is_some() {
                    view.allow_navigation(pid)?;
                }
                ensure!(
                    result.is_none(),
                    "more than one browser view at this origin, use one unambiguous tab"
                );
                result = Some(view);
            }
        }
        result.context(if codex_iab {
            "no embedded tab at the exact initial origin, check the open Codex browser panel"
        } else {
            "no selected browser page at the exact initial origin"
        })
    }
    fn key(&self) -> String {
        let pin = self.tab.as_ref().unwrap_or(&self.first);
        let identity = if self.web_app_window {
            format!("web-app-window-v1:{}", self.window.id())
        } else if let Some(mount) = &self.mount {
            format!(
                "iab-v1:{}:{}:{}:{}",
                self.window.id(),
                mount.host.id(),
                mount.slot.id(),
                pin.id()
            )
        } else {
            format!("{}:{}:{}", self.window.id(), self.tab.is_some(), pin.id())
        };
        let selected = hex::encode(Sha256::digest(identity));
        format!("{}.{selected}", Self::window_key(&self.window))
    }
    fn window_key(window: &Element) -> String {
        hex::encode(Sha256::digest(format!("window:{}", window.id())))
    }
    /// After registration, look up the native window by identity. Never
    /// search a second browser window by site or assume it still has focus.
    fn pinned(pid: u32, cursor: &Cursor, codex_iab: bool, follow_login: bool) -> Result<Self> {
        if codex_iab {
            Handoff::check_desktop(pid)?;
        }
        let (handle, _) = cursor.stamp.split_once('.').context("missing window pin")?;
        let app = Element::app(pid)?;
        app.short_timeout();
        let mut same = app
            .windows()?
            .into_iter()
            .filter(|w| Self::window_key(w) == handle);
        let window = same.next().context("original window unavailable")?;
        ensure!(same.next().is_none(), "ambiguous window pin");
        let mut views = Self::views(&window, codex_iab)?;
        if follow_login {
            for view in &mut views {
                view.allow_navigation(pid)?;
            }
        }
        let mut matching = views
            .into_iter()
            .filter(|scope| scope.key() == cursor.stamp);
        let scope = matching
            .next()
            .context("original tab or document unavailable")?;
        ensure!(matching.next().is_none(), "ambiguous tab pin");
        Ok(scope)
    }
    fn selected(&self) -> Result<Option<Element>> {
        if let Some(mount) = &self.mount {
            // Only the originally captured native references may match. The
            // document may be briefly absent during a navigation.
            ensure!(
                mount.slot.role().as_deref() == Some("AXGroup")
                    && self.tab.as_ref().and_then(Element::role).as_deref() == Some("AXGroup"),
                "original embedded tab closed"
            );
            let mut views = Self::views(&self.window, true)?
                .into_iter()
                .filter(|v| v.mount == self.mount && v.tab == self.tab);
            let page = views.next().map(|view| view.first);
            ensure!(views.next().is_none(), "ambiguous embedded tab");
            return Ok(page);
        }
        let current = shell(&self.window)?;
        if let Some(tab) = &self.tab {
            ensure!(tab.role().is_some(), "the original tab closed");
            if current.tab.as_ref() != Some(tab) {
                return Ok(None);
            }
        } else if self.web_app_window {
            ensure!(current.tab.is_none(), "web app acquired a tab strip");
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
    let scope = complete_read(|| {
        Scope::selection(
            rule.pid,
            rule.start(),
            None,
            rule.unique_window,
            rule.codex_iab,
            None,
        )
    })?;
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
    let pin = if scope.mount.is_some() {
        "codex-iab"
    } else if scope.tab.is_some() {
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
        let scope = Scope::pinned(rule.pid, cursor, rule.codex_iab, false)?;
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
    fn new(pid: u32, cursor: &Cursor, codex_iab: bool, follow_login: bool) -> Result<Self> {
        ensure!(
            cursor.position == i64::try_from(process::birth(pid)?)?
                && cursor.binding == process::boot()?,
            "browser instance changed"
        );
        let scope = complete_read(|| Scope::pinned(pid, cursor, codex_iab, follow_login))?;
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
    fn selected_page(&mut self) -> Result<Option<Element>> {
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
        if page.busy() {
            return Ok(None);
        }
        Ok(Some(page))
    }
    fn check(&mut self, rule: &Handoff) -> Result<Option<Element>> {
        let Some(page) = self.selected_page()? else {
            return Ok(None);
        };
        if page.origin().as_ref() != Some(&rule.origin) {
            return Ok(None);
        }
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
