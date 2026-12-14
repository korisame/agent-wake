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
}
impl Control {
    pub fn accepts(self, role: &str) -> bool {
        match self {
            Self::Button => role == "AXButton",
            Self::Toggle => matches!(role, "AXCheckBox" | "AXToggleButton" | "AXSwitch"),
            Self::Tab => matches!(role, "AXRadioButton" | "AXTab"),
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
    /// Require one window at this origin and path, even in the background.
    #[arg(long)]
    pub unique_window: bool,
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
        self.path = path_key(&self.path).context("use an exact public path without parameters")?;
        ensure!(
            !self.label.trim_end().ends_with(char::is_numeric),
            "omit the current count from the public label"
        );
        self.label = label(&self.label).context("use a short public label without identifiers")?;
        self.validate()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (2..=i32::MAX as u32).contains(&self.pid),
            "invalid browser PID"
        );
        for digest in [&self.origin, &self.path, &self.label] {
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
    /// A bare label is the zero state. Missing, abbreviated, ambiguous or
    /// saturated counters must never manufacture a zero followed by a rise.
    pub fn value(&self, raw: &str) -> Option<u32> {
        let name = raw.trim();
        if label(name).as_ref() == Some(&self.label) {
            return Some(0);
        }
        let (head, tail) = name.rsplit_once(char::is_whitespace)?;
        if tail.is_empty()
            || tail.len() > 6
            || (tail.len() > 1 && tail.starts_with('0'))
            || !tail.bytes().all(|c| c.is_ascii_digit())
            || label(head).as_ref() != Some(&self.label)
        {
            return None;
        }
        tail.parse().ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub count: u32,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub previous: Option<u32>,
}
impl Reading {
    pub fn initial(count: u32) -> Self {
        Self {
            count,
            available: true,
            previous: None,
        }
    }
    pub fn observe(&mut self, value: Option<u32>) -> bool {
        self.available = value.is_some();
        let Some(count) = value else { return false };
        let old = std::mem::replace(&mut self.count, count);
        self.previous = (old < count).then_some(old);
        self.previous.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> WebBadge {
        WebBadge {
            pid: 42,
            origin: "https://example.org".into(),
            path: "/inbox/list".into(),
            label: "New items".into(),
            role: Control::Toggle,
            unique_window: false,
        }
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
    fn pause_keep_position_drain_then_rearm() -> Result<()> {
        let mut b = Reading::initial(3);
        assert!(!b.observe(Some(3)));
        assert!(!b.observe(None));
        assert!(!b.available);
        assert_eq!(b.count, 3);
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
