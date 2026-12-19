//! Match a single public counter. The source contains only comparison keys.
//! Store numerical observations separately from the pinned browser identity.
use crate::{
    handoff::{label, parse_origin},
    sources::fingerprint,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Control {
    Button,
    Toggle,
    Tab,
    Link,
}
impl Control {
    pub fn accepts(self, role: &str) -> bool {
        match self {
            Self::Button => role == "AXButton",
            Self::Toggle => matches!(role, "AXCheckBox" | "AXToggleButton" | "AXSwitch"),
            Self::Tab => matches!(role, "AXRadioButton" | "AXTab"),
            Self::Link => role == "AXLink",
        }
    }
}

#[derive(clap::Args, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebBadge {
    /// PID of the verified, running browser.
    #[arg(long)]
    pub pid: u32,
    /// Exact HTTPS origin without credentials, path or parameters.
    #[arg(long)]
    pub origin: String,
    /// Public absolute path only, without query, fragment or identifiers.
    #[arg(long)]
    pub path: String,
    /// Public control label without its trailing number, e.g. Unread.
    #[arg(long)]
    pub label: String,
    /// Accessible role of the counter.
    #[arg(long, value_enum, default_value_t=Control::Button)]
    pub role: Control,
    /// Optional exact public page title after its bracketed count, even if scrolling.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_label: Option<String>,
    /// One health event if a normally scrolling positive title stops moving (30..3600 s).
    #[arg(long, requires = "title_label", value_parser = clap::value_parser!(u16).range(30..=3600))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_idle_seconds: Option<u16>,
    /// Only for sites where a bare link AND the exact unnumbered title mean zero.
    #[arg(long, requires = "title_label")]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub zero_on_bare_link: bool,
    /// Require one window at this origin and path, even in the background.
    #[arg(long)]
    pub unique_window: bool,
    /// Also signal a stable redirect to this distinct sign-in origin and the inbox's return.
    #[arg(long, requires = "unique_window")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_origin: Option<String>,
}

pub fn path_key(path: &str) -> Option<String> {
    if path.len() > 192
        || !path.starts_with('/')
        || path.contains("//")
        || path.split('/').any(|s| matches!(s, "." | ".."))
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._~-".contains(&b))
    {
        return None;
    }
    Some(fingerprint(&format!("web-badge-v1/path/{path}")))
}

impl WebBadge {
    pub fn normalize(&mut self) -> Result<()> {
        self.origin = parse_origin(&self.origin)
            .context("use an exact HTTPS origin without a path or credentials")?;
        if let Some(login) = &mut self.login_origin {
            *login = parse_origin(login)
                .context("use an exact sign-in origin without a path or credentials")?;
        }
        self.path = path_key(&self.path).context("use an exact public path without parameters")?;
        ensure!(
            !self.label.trim_end().ends_with(char::is_numeric),
            "omit the current count from the public label"
        );
        self.label = label(&self.label).context("use a short public label without identifiers")?;
        if let Some(name) = &mut self.title_label {
            ensure!(
                !name.contains(['【', '】', '[', ']', '(', ')']),
                "omit the bracketed count from the public title"
            );
            *name = label(name).context("use a short public title without identifiers")?;
        }
        self.validate()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.login_origin
                .as_ref()
                .is_none_or(|login| self.unique_window && login != &self.origin),
            "--login-origin needs --unique-window and a separate sign-in origin"
        );
        if let Some(seconds) = self.title_idle_seconds {
            ensure!(
                self.title_label.is_some() && (30..=3600).contains(&seconds),
                "a title idle limit needs a public rotating title and 30..3600 seconds"
            );
        }
        ensure!(
            !self.zero_on_bare_link || (self.role == Control::Link && self.title_label.is_some()),
            "use --zero-on-bare-link only with --role link and --title-label"
        );
        ensure!(
            (2..=i32::MAX as u32).contains(&self.pid),
            "invalid browser PID"
        );
        for digest in [&self.origin, &self.path, &self.label]
            .into_iter()
            .chain(&self.title_label)
            .chain(&self.login_origin)
        {
            ensure!(
                digest.len() == 64
                    && digest
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
                "invalid counter fingerprint"
            );
        }
        Ok(())
    }
    /// Sites with a title counter may show only a bare control during a
    /// slow sync. Preserve the last stable number until a digit is present.
    pub fn value(&self, raw: &str) -> Option<u32> {
        let name = raw.trim();
        if label(name).as_ref() == Some(&self.label) {
            return (self.title_label.is_none() || self.zero_on_bare_link).then_some(0);
        }
        let (head, tail) = name.rsplit_once(char::is_whitespace)?;
        if label(head).as_ref() != Some(&self.label) {
            return None;
        }
        decimal(tail)
    }
    pub fn confirms_empty_link(&self, title: &str) -> bool {
        self.zero_on_bare_link
            && self.role == Control::Link
            && self
                .title_label
                .as_ref()
                .is_some_and(|expected| label(title).as_ref() == Some(expected))
    }
    /// Reconstruct a rotating title around its only opening bracket. Never
    /// interpret a missing number as zero.
    pub fn title_value(&self, raw: &str) -> Option<u32> {
        self.title_sample(raw).map(|(count, _)| count)
    }
    /// Only the offset of the validated opening bracket is needed for liveness.
    pub fn title_sample(&self, raw: &str) -> Option<(u32, u8)> {
        let expected = self.title_label.as_ref()?;
        if raw.len() > 224 {
            return None;
        }
        let (i, open) = raw.match_indices(['【', '[', '(']).next()?;
        let close = match open {
            "【" => '】',
            "[" => ']',
            "(" => ')',
            _ => return None,
        };
        let (front, back) = raw.split_at(i);
        let rotated = format!("{}{front}", &back[open.len()..]);
        let (n, rest) = rotated.split_once(close)?;
        if rest.contains(['【', '】', '[', ']', '(', ')']) {
            return None;
        }
        if label(rest).as_ref() != Some(expected) {
            // Accessibility can trim the separating space at either end
            // of a scrolling title. Restore only the rotation boundary,
            // never insert spaces in the number or elsewhere in the text.
            let (_, left) = back.split_once(close)?;
            if front.is_empty()
                || left.is_empty()
                || label(&format!("{left} {front}")).as_ref() != Some(expected)
            {
                return None;
            }
        }
        Some((decimal(n)?, u8::try_from(i).ok()?))
    }
}

fn decimal(raw: &str) -> Option<u32> {
    if raw.is_empty()
        || raw.len() > 6
        || (raw.len() > 1 && raw.starts_with('0'))
        || !raw.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    raw.parse().ok()
}

/// The public title of one native app window. Never walk its children.
#[derive(clap::Args, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowBadge {
    /// PID of the running native app, verified by the caller.
    #[arg(long)]
    pub pid: u32,
    /// Exact public title without the count, for example Telegram.
    #[arg(long)]
    pub label: String,
}

impl WindowBadge {
    pub fn normalize(&mut self) -> Result<()> {
        ensure!(
            !self.label.contains(['(', ')', '[', ']', '【', '】']),
            "omit the count from the public app title"
        );
        self.label = label(&self.label).context("use a short public app title")?;
        self.validate()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (2..=i32::MAX as u32).contains(&self.pid)
                && self.label.len() == 64
                && self
                    .label
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "invalid app counter identity"
        );
        Ok(())
    }
    pub fn value(&self, raw: &str) -> Option<u32> {
        if raw.len() > 224 {
            return None;
        }
        let title = raw.trim();
        if label(title).as_ref() == Some(&self.label) {
            return Some(0);
        }
        for (left, right) in [('(', ')'), ('[', ']'), ('【', '】')] {
            if let Some((head, count)) = title.strip_suffix(right).and_then(|t| t.rsplit_once(left))
                && label(head).as_ref() == Some(&self.label)
            {
                return decimal(count);
            }
            if let Some((count, tail)) = title.strip_prefix(left).and_then(|t| t.split_once(right))
                && label(tail).as_ref() == Some(&self.label)
            {
                return decimal(count);
            }
        }
        None
    }
}

/// Access transitions are independent of unread count increases. A return
/// asks the caller to reconcile the gap, even if the counter is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    LoginRequired,
    WaitingForInbox,
    InboxReturned,
    SourceLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    /// Absent until the first verified count when registered during sign-in.
    pub count: Option<u32>,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
    /// A health event. It makes no claim about new items.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stalled: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub previous: Option<u32>,
}
impl Reading {
    pub fn initial(count: u32) -> Self {
        Self {
            count: Some(count),
            available: true,
            access: None,
            stalled: false,
            previous: None,
        }
    }
    pub fn waiting() -> Self {
        Self {
            count: None,
            available: false,
            access: Some(Access::WaitingForInbox),
            stalled: false,
            previous: None,
        }
    }
    pub fn waiting_for_inbox(&self) -> bool {
        self.access == Some(Access::WaitingForInbox)
    }
    pub fn interrupted(&self) -> bool {
        matches!(
            self.access,
            Some(Access::LoginRequired | Access::SourceLost)
        )
    }
    pub fn interrupt(&mut self, cause: Access) {
        debug_assert!(matches!(cause, Access::LoginRequired | Access::SourceLost));
        self.access = Some(cause);
        self.available = false;
        self.stalled = false;
        self.previous = None;
    }
    pub fn rearm(&mut self) -> Result<()> {
        ensure!(
            self.access != Some(Access::SourceLost),
            "review the lost browser and register a fresh pin"
        );
        self.access = match self.access {
            Some(Access::LoginRequired | Access::WaitingForInbox) => Some(Access::WaitingForInbox),
            _ => None,
        };
        self.available = false;
        self.stalled = false;
        self.previous = None;
        Ok(())
    }
    pub fn observe(&mut self, value: Option<u32>) -> bool {
        self.stalled = false;
        self.available = value.is_some();
        let Some(count) = value else { return false };
        let old = self.count.replace(count);
        if self.waiting_for_inbox() {
            self.previous = None;
            self.access = Some(Access::InboxReturned);
            return true;
        }
        self.previous = old.filter(|n| *n < count);
        self.previous.is_some()
    }
    pub fn mark_stalled(&mut self) {
        self.available = false;
        self.previous = None;
        self.stalled = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_public_app_title_with_an_exact_count() -> Result<()> {
        let mut rule = WindowBadge {
            pid: 52,
            label: "Telegram".into(),
        };
        rule.normalize()?;
        assert!(!serde_json::to_string(&rule)?.contains("Telegram"));
        for (s, n) in [
            ("Telegram", 0),
            ("Telegram (3)", 3),
            ("(8) Telegram", 8),
            ("[19] Telegram", 19),
            ("Telegram【5】", 5),
        ] {
            assert_eq!(rule.value(s), Some(n));
        }
        for s in [
            "Telegram (1) (2)",
            "Telegram (99+)",
            "Telegram [4)",
            "Telegram (01)",
            "Telegram (5) - private",
            "Other (5)",
            "Telegram 2",
            "Telegram (-1)",
            "Telegram (1000000)",
        ] {
            assert_eq!(rule.value(s), None);
        }
        for s in ["Telegram (1)", "Account #123", "user@example.org"] {
            assert!(
                WindowBadge {
                    pid: 52,
                    label: s.into()
                }
                .normalize()
                .is_err()
            );
        }
        Ok(())
    }

    fn example() -> WebBadge {
        WebBadge {
            pid: 42,
            origin: "https://example.org".into(),
            path: "/inbox/list".into(),
            label: "New items".into(),
            role: Control::Toggle,
            title_label: None,
            title_idle_seconds: None,
            zero_on_bare_link: false,
            unique_window: false,
            login_origin: None,
        }
    }
    #[test]
    fn login_is_opt_in_distinct_and_never_stores_site_names() -> Result<()> {
        let mut old = example();
        old.normalize()?;
        let legacy = serde_json::to_string(&old)?;
        assert!(!legacy.contains("login_origin"));
        assert_eq!(serde_json::from_str::<WebBadge>(&legacy)?, old);
        for (unique_window, origin) in [
            (false, "https://login.example.org"),
            (true, "https://example.org:443"),
            (true, "http://login.example.org"),
            (true, "https://login.example.org/sign-in"),
            (true, "https://name@login.example.org"),
            (true, "https://login.example.org?q=private"),
        ] {
            let mut invalid = WebBadge {
                unique_window,
                login_origin: Some(origin.into()),
                ..example()
            };
            assert!(invalid.normalize().is_err());
        }
        let mut rule = WebBadge {
            unique_window: true,
            login_origin: Some("https://login.example.org".into()),
            ..example()
        };
        rule.normalize()?;
        let stored = serde_json::to_string(&rule)?;
        assert!(!stored.contains("example.org"));
        let mut damaged: WebBadge = serde_json::from_str(&stored)?;
        damaged.login_origin = Some("raw".into());
        assert!(damaged.validate().is_err());
        Ok(())
    }

    #[test]
    fn one_access_cycle_survives_restart_and_then_detects_arrivals() -> Result<()> {
        for initial in [None, Some(0), Some(3)] {
            for returned in [0, 3, 5] {
                let mut reading = if let Some(count) = initial {
                    let mut r = Reading::initial(count);
                    r.interrupt(Access::LoginRequired);
                    assert!(r.interrupted() && !r.available);
                    r.rearm()?;
                    r
                } else {
                    Reading::waiting()
                };
                assert!(reading.waiting_for_inbox());
                assert!(!reading.observe(None));
                assert_eq!(reading.count, initial);
                let mut restored: Reading = serde_json::from_slice(&serde_json::to_vec(&reading)?)?;
                assert!(restored.observe(Some(returned)));
                assert_eq!(restored.access, Some(Access::InboxReturned));
                assert_eq!(restored.previous, None);
                assert!(restored.available && !restored.interrupted());
                restored.rearm()?;
                assert!(!restored.observe(Some(returned)));
                assert_eq!(restored, Reading::initial(returned));
                assert!(restored.observe(Some(returned + 1)));
                assert_eq!(restored.previous, Some(returned));
                restored.interrupt(Access::SourceLost);
                assert!(restored.rearm().is_err());
                assert!(restored.interrupted() && !restored.available);
                assert_eq!(restored.count, Some(returned + 1));
            }
        }
        Ok(())
    }

    #[test]
    fn idle_guard_is_opt_in_and_requires_an_exact_public_title() -> Result<()> {
        let mut base = example();
        base.normalize()?;
        let old = serde_json::to_string(&base)?;
        assert!(!old.contains("title_idle_seconds"));
        let mut rule: WebBadge = serde_json::from_str(&old)?;
        rule.title_idle_seconds = Some(30);
        assert!(rule.validate().is_err());
        rule.title_label = label("New mail");
        for seconds in [0, 29, 3601, u16::MAX] {
            rule.title_idle_seconds = Some(seconds);
            assert!(rule.validate().is_err());
        }
        for seconds in [30, 300, 3600] {
            rule.title_idle_seconds = Some(seconds);
            rule.validate()?;
        }
        assert_eq!(rule.title_sample("【3】New mail"), Some((3, 0)));
        assert_eq!(rule.title_sample("mail【3】New "), Some((3, 4)));
        assert_eq!(rule.title_sample("mail【3】Private "), None);
        assert_eq!(rule.title_sample("【9】"), None);
        Ok(())
    }
    #[test]
    fn stalled_is_not_an_increase_and_keeps_the_last_good_number() -> Result<()> {
        let mut reading: Reading = serde_json::from_str(r#"{"count":3,"available":true}"#)?;
        assert_eq!(reading, Reading::initial(3));
        assert!(!serde_json::to_string(&reading)?.contains("stalled"));
        assert!(reading.observe(Some(4)));
        reading.mark_stalled();
        assert!(reading.stalled);
        assert!(!reading.available);
        assert_eq!(reading.previous, None);
        assert_eq!(reading.count, Some(4));
        assert!(!reading.observe(Some(4)));
        assert_eq!(reading, Reading::initial(4));
        assert!(reading.observe(Some(5)));
        assert_eq!(reading.previous, Some(4));
        Ok(())
    }
    #[test]
    fn public_exact_comparison_only() -> Result<()> {
        let mut rule = example();
        rule.normalize()?;
        let serialized = serde_json::to_string(&rule)?;
        for private in ["New items", "example.org", "inbox"] {
            assert!(!serialized.contains(private));
        }
        assert!(rule.role.accepts("AXCheckBox"));
        assert!(!rule.role.accepts("AXTextField"));
        assert!(Control::Link.accepts("AXLink"));
        assert!(!Control::Link.accepts("AXTextField"));
        assert!(!Control::Button.accepts("AXLink"));
        for (n, count) in [
            ("New items", 0),
            ("New items 0", 0),
            ("New  items\n  23 ", 23),
            ("New items 4", 4),
        ] {
            assert_eq!(rule.value(n), Some(count));
        }
        for n in [
            "New items (2)",
            "New items 99+",
            "Other New items 9",
            "New items 001",
            "New items 2 more",
            "New items 1000000",
            "New items 3.5",
            "New items -1",
            "New items １２",
            "New items\u{202e} 7",
            "NEW items 7",
        ] {
            assert_eq!(rule.value(n), None);
        }
        Ok(())
    }
    #[test]
    fn reject_paths_and_raw_state() {
        for p in [
            "//a.b", "test", "/../out", "/./x", "/x?token", "/a#b", "/a%2fb", "/a\\b", "",
        ] {
            assert!(path_key(p).is_none());
        }
        assert_ne!(path_key("/inbox"), path_key("/inbox/"));
        assert!(example().validate().is_err());
        assert!(
            WebBadge {
                label: "Unread 3".into(),
                ..example()
            }
            .normalize()
            .is_err()
        );
    }
    #[test]
    fn bare_link_zero_needs_an_explicit_matching_public_title() -> Result<()> {
        let mut rule = example();
        rule.zero_on_bare_link = true;
        rule.title_label = Some("Inbox".into());
        assert!(rule.clone().normalize().is_err());
        rule.role = Control::Link;
        rule.normalize()?;
        assert_eq!(rule.value("New items"), Some(0));
        assert!(rule.confirms_empty_link("Inbox"));
        assert!(!rule.confirms_empty_link("Loading"));
        assert!(!rule.confirms_empty_link("Inbox (1)"));
        assert_eq!(rule.title_value("(1) Inbox"), Some(1));
        Ok(())
    }
    #[test]
    fn a_slow_title_sync_does_not_erase_the_baseline() -> Result<()> {
        let mut rule = example();
        rule.title_label = Some("New mail".into());
        rule.normalize()?;
        let mut previous = Reading::initial(3);
        for unconfirmed in ["New items", "New items, New messages", "New items …"] {
            assert!(!previous.observe(rule.value(unconfirmed)));
            assert!(!previous.available);
            assert_eq!(previous.count, Some(3));
        }
        assert!(!previous.observe(rule.title_value("[3]New mail")));
        assert!(previous.available);
        assert!(!previous.observe(rule.value("New items 0")));
        assert_eq!(previous.count, Some(0));
        assert_eq!(rule.title_value("【0】New mail"), Some(0));
        assert!(previous.observe(rule.title_value("(1)New mail")));
        Ok(())
    }
    #[test]
    fn rotating_title_requires_a_single_exact_public_label() -> Result<()> {
        let mut rule = example();
        assert_eq!(rule.title_value("【12】New mail"), None);
        rule.title_label = Some("New mail".into());
        rule.normalize()?;
        assert!(!serde_json::to_string(&rule)?.contains("New mail"));
        for s in ["【12】New mail", "[12] New mail", "(12)New mail"] {
            for (i, _) in s.char_indices() {
                let (a, b) = s.split_at(i);
                let rotated = format!("{b}{a}");
                assert_eq!(rule.title_value(&rotated), Some(12));
                assert_eq!(rule.title_value(rotated.trim()), Some(12));
            }
        }
        for invalid in [
            "New mail",
            "【3】Newmail",
            "【3】Other mail",
            "[3)New mail",
            "(4)(4)New mail",
            "[08]New mail",
            "[2]New mail [2]",
            "(20+)New mail",
            "[２]New mail",
            "【1】New mail from someone",
            "[1234567]New mail",
            "【】New mail",
        ] {
            assert_eq!(rule.title_value(invalid), None);
        }
        for invalid in ["[13] New mail", "private@example.invalid", "Account 1234"] {
            assert!(
                WebBadge {
                    title_label: Some(invalid.into()),
                    ..example()
                }
                .normalize()
                .is_err()
            );
        }
        Ok(())
    }
    #[test]
    fn pause_keep_position_drain_then_rearm() -> Result<()> {
        let mut b = Reading::initial(3);
        assert!(!b.observe(Some(3)));
        assert!(!b.observe(None));
        assert!(!b.available);
        assert_eq!(b.count, Some(3));
        let data = serde_json::to_vec(&b)?;
        let mut b: Reading = serde_json::from_slice(&data)?;
        assert!(!b.observe(Some(3)));
        assert!(b.available);
        assert!(b.observe(Some(6)));
        assert_eq!(b.previous, Some(3));
        assert!(!b.observe(Some(6)));
        assert!(!b.observe(Some(0)));
        assert!(b.observe(Some(1)));
        assert_eq!(b.previous, Some(0));
        Ok(())
    }
}
