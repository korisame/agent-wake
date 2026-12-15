//! Small, read-only ApplicationServices boundary. The only value query is the
//! selection bit of a native tab, outside every web area. No keyboard, URL
//! strings, text values, cookies, screenshots or actions cross this boundary.
use agent_wake::handoff::{Role, label, site};
use anyhow::{Context, Result, ensure};
use core_foundation::{
    array::CFArray,
    base::{CFHash, CFType, CFTypeID, CFTypeRef, TCFType},
    boolean::CFBoolean,
    number::CFNumber,
    runloop::{
        CFRunLoop, CFRunLoopRunResult, CFRunLoopSource, CFRunLoopSourceRef, kCFRunLoopDefaultMode,
    },
    string::{CFString, CFStringGetLength, CFStringRef},
    url::{CFURL, CFURLCopyHostName, CFURLCopyPath, CFURLCopyScheme, CFURLGetPortNumber},
};
use std::{cell::Cell, ffi::c_void, ptr, time::Duration};

type Callback = extern "C" fn(CFTypeRef, CFTypeRef, CFStringRef, *mut c_void);
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXUIElementGetTypeID() -> CFTypeID;
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementGetPid(ui: CFTypeRef, pid: *mut i32) -> i32;
    fn AXUIElementSetMessagingTimeout(ui: CFTypeRef, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(ui: CFTypeRef, key: CFStringRef, value: *mut CFTypeRef)
    -> i32;
    fn AXObserverCreate(pid: i32, callback: Callback, observer: *mut CFTypeRef) -> i32;
    fn AXObserverAddNotification(
        observer: CFTypeRef,
        ui: CFTypeRef,
        key: CFStringRef,
        context: *mut c_void,
    ) -> i32;
    fn AXObserverGetRunLoopSource(observer: CFTypeRef) -> CFRunLoopSourceRef;
}

pub fn authorized() -> bool {
    // SAFETY: the nonprompting query has no arguments.
    unsafe { AXIsProcessTrusted() != 0 }
}
// A missing optional AX attribute is normal. A partial traversal caused by an
// interrupted IPC or a destroyed element cannot prove absence or uniqueness.
thread_local! {static COMPLETE:Cell<bool>=const{Cell::new(true)};}
pub fn begin_read() {
    COMPLETE.with(|c| c.set(true));
}
pub fn complete() -> bool {
    COMPLETE.with(Cell::get)
}
fn short(s: CFString) -> Option<String> {
    // SAFETY: this is a live, type-checked CF string.
    (unsafe { CFStringGetLength(s.as_concrete_TypeRef()) } <= 192).then(|| s.to_string())
}
fn part(s: CFStringRef) -> Option<String> {
    if s.is_null() {
        return None;
    }
    // SAFETY: private helper consumes a non-null Create/Copy result.
    short(unsafe { CFString::wrap_under_create_rule(s) })
}
#[derive(Clone, PartialEq)]
pub struct Element(CFType);
impl Element {
    fn raw(&self) -> CFTypeRef {
        self.0.as_CFTypeRef()
    }
    fn from_cf(v: CFType) -> Option<Self> {
        // SAFETY: AXUIElementGetTypeID is the type constant for the current OS.
        (v.type_of() == unsafe { AXUIElementGetTypeID() }).then_some(Self(v))
    }
    pub fn app(pid: u32) -> Result<Self> {
        ensure!(authorized(), "Accessibility unavailable in this host");
        // SAFETY: a valid pid_t and the Create rule. This does not launch the application.
        let p = unsafe { AXUIElementCreateApplication(i32::try_from(pid)?) };
        ensure!(!p.is_null(), "application unavailable");
        // SAFETY: non-null AXUIElement from the Create call above.
        Ok(Self(unsafe { CFType::wrap_under_create_rule(p) }))
    }
    pub fn short_timeout(&self) {
        // SAFETY: this is a valid AX object. Only the local IPC proxy is affected.
        unsafe {
            AXUIElementSetMessagingTimeout(self.raw(), 0.35);
        }
    }
    pub fn id(&self) -> usize {
        // SAFETY: CFHash borrows a live CFType.
        unsafe { CFHash(self.raw()) }
    }
    fn attr(&self, name: &str) -> Option<CFType> {
        let key = CFString::new(name);
        let mut out = ptr::null();
        // SAFETY: valid AX element, CFString and one writable result slot.
        let status = unsafe {
            AXUIElementCopyAttributeValue(self.raw(), key.as_concrete_TypeRef(), &mut out)
        };
        if status != 0 || out.is_null() {
            // kAXErrorAttributeUnsupported, kAXErrorNotImplemented, kAXErrorNoValue.
            if !matches!(status, -25205 | -25208 | -25212) {
                COMPLETE.with(|c| c.set(false));
            }
            return None;
        }
        // SAFETY: the successful Copy call transferred ownership.
        Some(unsafe { CFType::wrap_under_create_rule(out) })
    }
    fn text(&self, name: &str) -> Option<String> {
        short(self.attr(name)?.downcast_into::<CFString>()?)
    }
    fn flag(&self, name: &str) -> Option<bool> {
        let v = self.attr(name)?;
        if let Some(b) = v.downcast::<CFBoolean>() {
            return Some(bool::from(b));
        }
        Some(v.downcast::<CFNumber>()?.to_i32()? != 0)
    }
    pub fn focused_window(&self) -> Option<Self> {
        Self::from_cf(self.attr("AXFocusedWindow")?)
    }
    fn list(&self, key: &str, max: usize) -> Result<Vec<Self>> {
        let Some(a) = self.attr(key) else {
            return Ok(Vec::new());
        };
        let a = a
            .downcast_into::<CFArray>()
            .context("invalid control list")?;
        ensure!(
            a.len() >= 0 && a.len() as usize <= max,
            "control list too large"
        );
        a.get_all_values()
            .into_iter()
            .map(|v| {
                ensure!(!v.is_null(), "missing accessibility object");
                // SAFETY: AXWindows and AXChildren are arrays of CF objects. The
                // live array retains them until wrap_under_get_rule retains each.
                Self::from_cf(unsafe { CFType::wrap_under_get_rule(v) })
                    .context("invalid accessibility object")
            })
            .collect()
    }
    pub fn windows(&self) -> Result<Vec<Self>> {
        self.list("AXWindows", 32)
    }
    pub fn window_count(&self, rule: &agent_wake::web_badge::WindowBadge) -> Option<u32> {
        if self.role().as_deref() != Some("AXWindow") {
            return None;
        }
        rule.value(&self.text("AXTitle")?)
    }
    pub fn children(&self) -> Result<Vec<Self>> {
        self.list("AXChildren", 1024)
    }
    pub fn role(&self) -> Option<String> {
        self.text("AXRole")
    }
    // Called only in the native window shell, never in a page or a sheet.
    pub fn chrome_tab(&self, role: &str) -> Option<bool> {
        if role != "AXRadioButton" && role != "AXTab" {
            return None;
        }
        if role != "AXTab" && self.text("AXSubrole").as_deref() != Some("AXTabButton") {
            return None;
        }
        self.flag("AXSelected").or_else(|| self.flag("AXValue"))
    }
    pub fn busy(&self) -> bool {
        self.flag("AXLoaded") == Some(false) || self.flag("AXElementBusy") == Some(true)
    }
    pub(super) fn desktop_root(&self) -> bool {
        let Some(u) = self.attr("AXURL").and_then(|v| v.downcast_into::<CFURL>()) else {
            return false;
        };
        let raw = u.as_concrete_TypeRef();
        // SAFETY: the CFURL remains live throughout the component queries.
        unsafe {
            part(CFURLCopyScheme(raw)).as_deref() == Some("app")
                && part(CFURLCopyHostName(raw)).as_deref() == Some("-")
                && CFURLGetPortNumber(raw) == -1
        }
    }
    /// Only for groups in the desktop shell. Never on site content.
    pub(super) fn desktop_layer(&self, marker: &str) -> bool {
        let Some(list) = self
            .attr("AXDOMClassList")
            .and_then(|v| v.downcast_into::<CFArray>())
        else {
            return false;
        };
        if !(4..=32).contains(&list.len()) {
            return false;
        }
        let mut required = ["pointer-events-none", "fixed", "inset-0", marker];
        for value in list.get_all_values() {
            if value.is_null() {
                return false;
            }
            // SAFETY: the live AX attribute array retains its CF objects.
            let item = unsafe { CFType::wrap_under_get_rule(value) };
            if let Some(name) = item.downcast_into::<CFString>().and_then(short)
                && let Some(token) = required.iter_mut().find(|v| **v == name)
            {
                *token = "";
            }
        }
        required == [""; 4]
    }
    pub fn origin(&self) -> Option<String> {
        let u = self.attr("AXURL")?.downcast_into::<CFURL>()?;
        let r = u.as_concrete_TypeRef();
        // SAFETY: r is a live, type-checked CFURL. Copy only the three origin components.
        let (scheme, host, port) = unsafe {
            (
                part(CFURLCopyScheme(r)),
                part(CFURLCopyHostName(r)),
                CFURLGetPortNumber(r),
            )
        };
        let port = if port == -1 {
            None
        } else {
            Some(u16::try_from(port).ok()?)
        };
        site(&scheme?, &host?, port)
    }
    pub fn matches_path(&self, expected: &str) -> bool {
        let Some(u) = self.attr("AXURL").and_then(|v| v.downcast_into::<CFURL>()) else {
            return false;
        };
        // SAFETY: u owns a live CFURL. Copy just the path, never the query or fragment.
        let path = part(unsafe { CFURLCopyPath(u.as_concrete_TypeRef()) });
        path.as_deref()
            .and_then(agent_wake::web_badge::path_key)
            .as_deref()
            == Some(expected)
    }
    fn counter_label(&self) -> Option<String> {
        self.text("AXTitle")
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.text("AXDescription"))
    }
    pub fn confirms_empty_link(&self, rule: &agent_wake::web_badge::WebBadge) -> bool {
        self.role().as_deref() == Some("AXWebArea")
            && self
                .counter_label()
                .is_some_and(|title| rule.confirms_empty_link(&title))
    }
    pub fn badge_sample(
        &self,
        rule: &agent_wake::web_badge::WebBadge,
    ) -> Option<(u32, Option<u8>)> {
        let role = self.role()?;
        if role == "AXWebArea" {
            rule.title_label.as_ref()?;
            let (n, offset) = rule.title_sample(&self.counter_label()?)?;
            return Some((n, Some(offset)));
        }
        if !rule.role.accepts(&role) {
            return None;
        }
        Some((rule.value(&self.counter_label()?)?, None))
    }
    pub fn public_label(&self, role: &str) -> Option<(Role, String, Option<bool>)> {
        let kind = match role {
            "AXButton" => Role::Button,
            "AXLink" => Role::Link,
            "AXHeading" => Role::Heading,
            _ => return None,
        };
        let name = self
            .text("AXTitle")
            .filter(|t| !t.trim().is_empty())
            .or_else(|| self.text("AXDescription"))?;
        let enabled = self
            .flag("AXEnabled")
            .or_else(|| (kind == Role::Heading).then_some(true));
        Some((kind, label(&name)?, enabled))
    }
}

thread_local! {static CHANGED:Cell<bool>=const{Cell::new(false)};}
extern "C" fn changed(_: CFTypeRef, _: CFTypeRef, _: CFStringRef, _: *mut c_void) {
    // No outside pointers are stored. The observer is driven on this same thread.
    let _ = CHANGED.try_with(|c| c.set(true));
}
pub struct Observer {
    _token: CFType,
    source: CFRunLoopSource,
    queue: CFRunLoop,
}
impl Observer {
    pub fn subscribe(node: &Element, events: &[&str]) -> Result<Self> {
        let mut pid = 0;
        // SAFETY: valid AX object and an i32 output parameter.
        let result = unsafe { AXUIElementGetPid(node.raw(), &mut pid) };
        ensure!(result == 0 && pid > 1, "control lost");
        let mut raw = ptr::null();
        // SAFETY: static callback and a writable AXObserverRef slot.
        let status = unsafe { AXObserverCreate(pid, changed, &mut raw) };
        ensure!(status == 0 && !raw.is_null(), "observer unavailable");
        // SAFETY: Create rule on a successful AXObserverCreate result.
        let token = unsafe { CFType::wrap_under_create_rule(raw) };
        let mut count = 0;
        for event in events {
            let n = CFString::new(event);
            // SAFETY: the observer and AX object are live, no refcon is used.
            let rc = unsafe {
                AXObserverAddNotification(raw, node.raw(), n.as_concrete_TypeRef(), ptr::null_mut())
            };
            if rc == 0 {
                count += 1
            }
        }
        ensure!(count > 0, "notifications unavailable");
        // SAFETY: the source from GetRunLoopSource is borrowed from the live observer.
        let borrowed = unsafe { AXObserverGetRunLoopSource(raw) };
        ensure!(!borrowed.is_null(), "missing observer queue");
        // SAFETY: retain the source until it is removed from the current run loop.
        let source = unsafe { CFRunLoopSource::wrap_under_get_rule(borrowed) };
        let queue = CFRunLoop::get_current();
        // SAFETY: immutable CoreFoundation mode constant.
        queue.add_source(&source, unsafe { kCFRunLoopDefaultMode });
        Ok(Self {
            _token: token,
            source,
            queue,
        })
    }
}
impl Drop for Observer {
    fn drop(&mut self) {
        // SAFETY: same thread and constant used at subscription.
        self.queue
            .remove_source(&self.source, unsafe { kCFRunLoopDefaultMode });
    }
}
pub fn drain_burst(window: Duration) -> Result<()> {
    if !window.is_zero() {
        // SAFETY: the immutable system constant selects this thread's queue.
        let status = CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, window, false);
        ensure!(
            status == CFRunLoopRunResult::TimedOut,
            "observer queue stopped"
        );
        CHANGED.with(|c| c.set(false));
    }
    Ok(())
}
pub fn wait_for_change(timeout: Duration) -> Result<bool> {
    let until = std::time::Instant::now() + timeout;
    loop {
        if CHANGED.with(|c| c.replace(false)) {
            return Ok(true);
        }
        let remaining = until.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Ok(false);
        }
        // SAFETY: standard immutable mode constant. Unrelated run-loop inputs are ignored.
        match CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, remaining, true) {
            CFRunLoopRunResult::TimedOut => return Ok(false),
            CFRunLoopRunResult::HandledSource => {}
            _ => anyhow::bail!("observer ended"),
        }
    }
}
