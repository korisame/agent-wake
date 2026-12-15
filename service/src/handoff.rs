//! Exact, caller-chosen conditions for the return from a human step.
//! Only comparisons survive registration. No site URL, page text or form data.
use crate::sources::fingerprint;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Button,
    Link,
    Heading,
}

#[derive(clap::Args, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    /// PID of the running browser, as the current macOS user.
    #[arg(long)]
    pub pid: u32,
    /// Exact HTTPS origin of the returned page, without paths or parameters.
    #[arg(long)]
    pub origin: String,
    /// If different, exact initial origin of the human step.
    #[arg(long)]
    pub from_origin: Option<String>,
    /// Exact public name of a new control. Never provide a code, URL or identifier.
    #[arg(long)]
    pub ready: String,
    /// Require a public button, link or heading to be present first and gone on return.
    #[arg(long)]
    pub pending: Option<String>,
    #[arg(long, value_enum, default_value_t=Role::Button)]
    pub role: Role,
    /// Require a unique disabled button initially, then the same button name enabled.
    #[arg(long)]
    #[serde(default)]
    pub when_enabled: bool,
    /// Instead of the browser's focused window, require exactly one selected tab at the initial origin.
    #[arg(long)]
    pub unique_window: bool,
    /// Pin one embedded browser tab in Codex Desktop across all its windows.
    /// With --target codex, deliver to the original thread, never a fork.
    #[arg(long)]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub codex_iab: bool,
    /// Only for browsers with missing events. Recheck the same local view after 2 to 60 quiet seconds.
    #[arg(long, value_parser=clap::value_parser!(u8).range(2..=60))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconcile_seconds: Option<u8>,
}
fn hash(context: &str, s: &str) -> String {
    fingerprint(&format!("handoff-v1/{context}/{s}"))
}
pub fn label(raw: &str) -> Option<String> {
    if raw.len() > 192 || raw.chars().any(|c| c.is_control() && !c.is_whitespace()) {
        return None;
    }
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut digits = 0;
    for c in name.chars() {
        if c.is_numeric() {
            digits += 1
        } else {
            digits = 0
        }
        if digits >= 4
            || matches!(c,'@'|'?'|'#'|'='|'\\'|'/'|'<'|'>'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        {
            return None;
        }
    }
    (name.chars().count() <= 96 && name.chars().filter(|c| c.is_alphabetic()).count() >= 2)
        .then(|| hash("label", &name))
}
/// Origin components only. The native reader never asks for a string representation of a URL.
pub fn site(scheme: &str, host: &str, port: Option<u16>) -> Option<String> {
    if !host.is_ascii() || host.len() > 253 || port == Some(0) {
        return None;
    }
    let host = host.to_ascii_lowercase();
    if host.split('.').any(|l| {
        l.is_empty()
            || l.len() > 63
            || l.starts_with('-')
            || l.ends_with('-')
            || !l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    }) {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    match scheme.as_str() {
        "https" => {}
        "http" if host == "127.0.0.1" && port.is_some() => {}
        _ => return None,
    }
    Some(hash(
        "origin",
        &format!("{scheme}://{host}:{}", port.unwrap_or(443)),
    ))
}
pub(crate) fn parse_origin(x: &str) -> Option<String> {
    let x = x.strip_suffix('/').unwrap_or(x);
    let (s, h) = x.split_once("://")?;
    let (h, p) = match h.split_once(':') {
        None => (h, None),
        Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) && !p.starts_with('0') => {
            (h, Some(p.parse().ok()?))
        }
        _ => return None,
    };
    site(s, h, p)
}
impl Handoff {
    /// The caller checks the owning user, boot and PID birth separately. Do
    /// not accept renderer helpers or treat an arbitrary web page as an app.
    pub fn check_desktop(pid: u32) -> Result<()> {
        let exe = crate::ipc::process_path(i32::try_from(pid)?)?;
        let app = exe.ancestors().nth(3).context("expected Codex Desktop")?;
        ensure!(
            (exe.ends_with("Contents/MacOS/ChatGPT") || exe.ends_with("Contents/MacOS/Codex"))
                && crate::alerts::identify(app)?.0 == "com.openai.codex",
            "use the main Codex Desktop process for --codex-iab"
        );
        Ok(())
    }
    pub fn normalize(&mut self) -> Result<()> {
        let host = |x: &str| {
            parse_origin(x).ok_or_else(|| {
                anyhow::anyhow!(
                    "use an exact HTTPS origin only, without credentials, path, query or fragment"
                )
            })
        };
        let marker = |x: &str| {
            label(x).ok_or_else(|| {
                anyhow::anyhow!(
                    "use a short public control name only, never a code, address or URL"
                )
            })
        };
        self.origin = host(&self.origin)?;
        self.from_origin = self
            .from_origin
            .as_deref()
            .map(host)
            .transpose()?
            .filter(|s| s != &self.origin);
        self.ready = marker(&self.ready)?;
        self.pending = self.pending.as_deref().map(marker).transpose()?;
        if self.codex_iab {
            // Embedded tabs can stay mounted outside the active chat. Never
            // let window focus silently break a tie at registration.
            self.unique_window = true;
        }
        self.validate()
    }
    pub fn start(&self) -> &str {
        self.from_origin.as_ref().unwrap_or(&self.origin)
    }
    pub fn validate(&self) -> Result<()> {
        let digest = |s: &String| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        ensure!(
            (2..=i32::MAX as u32).contains(&self.pid),
            "invalid browser PID"
        );
        ensure!(
            !self.codex_iab || self.unique_window,
            "in-app browser requires unambiguous window selection"
        );
        ensure!(
            digest(&self.origin)
                && digest(&self.ready)
                && self.pending.as_ref().is_none_or(digest)
                && self.from_origin.as_ref().is_none_or(digest),
            "invalid handoff fingerprints"
        );
        ensure!(
            self.pending.as_ref() != Some(&self.ready),
            "waiting and ready controls must be different"
        );
        ensure!(
            !self.when_enabled || (self.role == Role::Button && self.from_origin.is_none()),
            "--when-enabled requires a button on one origin"
        );
        ensure!(
            self.reconcile_seconds.is_none_or(|n| (2..=60).contains(&n)),
            "invalid local reconciliation window"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_handoff_is_explicit_and_preserves_older_rules() -> Result<()> {
        let mut rule: Handoff = serde_json::from_value(serde_json::json!({
            "pid": 42, "role": "link", "unique_window": false,
            "origin": "https://app.example.org", "ready": "Open project",
            "pending": "Sign in"
        }))?;
        assert!(!rule.codex_iab);
        assert!(serde_json::to_value(&rule)?.get("codex_iab").is_none());
        rule.codex_iab = true;
        rule.normalize()?;
        assert!(rule.unique_window);
        let json = serde_json::to_string(&rule)?;
        for marker in ["example.org", "Open project", "Sign in"] {
            assert!(!json.contains(marker));
        }
        assert_eq!(serde_json::from_str::<Handoff>(&json)?, rule);
        rule.unique_window = false;
        assert!(rule.validate().is_err());
        Ok(())
    }

    #[test]
    fn command_line_process_cannot_act_as_an_embedded_browser() {
        assert!(Handoff::check_desktop(std::process::id()).is_err());
    }

    #[test]
    fn exact_origin() {
        assert!(parse_origin("https://example.org").is_some());
        assert_eq!(
            parse_origin("https://Example.org/"),
            parse_origin("https://example.org:443")
        );
        assert_ne!(
            parse_origin("https://example.org"),
            parse_origin("https://example.org.evil.org")
        );
        assert_ne!(
            parse_origin("https://example.org"),
            parse_origin("https://example.org:444")
        );
        assert_ne!(
            parse_origin("http://127.0.0.1:8001"),
            parse_origin("http://127.0.0.1:8002")
        );
        for s in [
            "http://example.org",
            "https://example.org?x",
            "https://x@a.b",
            "http://localhost:1234",
            "https://t.test/ok",
            "https://t.test/#a",
            "https://t.test////",
            "javascript:alert(1)",
            "https://t.test.",
            "https://*.example.org",
            "https://a:0",
            "https://t.test:65536",
            "https://t.test:0001",
            "https://a%2eb.com",
            "https://example.org\\@x",
            "https://127.0.0.1:12/foo",
        ] {
            assert!(parse_origin(s).is_none())
        }
    }
    #[test]
    fn match_only_a_public_exact_name() {
        assert_eq!(label("Apri  progetto"), label(" Apri\nprogetto "));
        assert_ne!(label("Apri progetto"), label("Apri progetto nuovo"));
        assert_ne!(label("Log out"), label("Log in"));
        for s in [
            "",
            "222222",
            "Value 1234",
            "address@example.org",
            "https://example.org",
            "name=secret",
            "go\u{202e}home",
        ] {
            assert!(label(s).is_none())
        }
    }
}
