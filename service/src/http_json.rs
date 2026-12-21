//! Bounded, read-only polling watch for a public HTTPS JSON endpoint using /usr/bin/curl.
//! Never retains response bodies, credentials, cookies or arbitrary headers.
use crate::sources::{Cursor, fingerprint};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fmt,
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const CURL_BIN: &str = "/usr/bin/curl";
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_META_BYTES: usize = 4096;
const MAX_REDIRECTS: usize = 3;
const MAX_HEADER_BYTES: usize = 256;
const MIN_INTERVAL_SECS: u64 = 300;
const MAX_INTERVAL_SECS: u64 = 604_800;

#[derive(Debug)]
struct PermanentError(String);

impl fmt::Display for PermanentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PermanentError {}

fn permanent(msg: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(PermanentError(msg.into()))
}

pub fn is_permanent(err: &anyhow::Error) -> bool {
    err.downcast_ref::<PermanentError>().is_some()
}

fn parse_interval(input: &str) -> Result<u64, String> {
    let (digits, weight) = match input.as_bytes().last() {
        Some(b's') => (&input[..input.len() - 1], 1_u64),
        Some(b'm') => (&input[..input.len() - 1], 60_u64),
        Some(b'h') => (&input[..input.len() - 1], 3600_u64),
        Some(b'd') => (&input[..input.len() - 1], 86_400_u64),
        _ => (input, 1_u64),
    };
    let plain = digits.strip_prefix('+').unwrap_or(digits);
    if plain.is_empty() || !plain.bytes().all(|c| c.is_ascii_digit()) {
        return Err("use whole seconds or a duration like 5m, 1h, 6h or 1d".into());
    }
    digits
        .parse::<u64>()
        .ok()
        .and_then(|value| value.checked_mul(weight))
        .filter(|value| (MIN_INTERVAL_SECS..=MAX_INTERVAL_SECS).contains(value))
        .ok_or_else(|| {
            format!("interval must be between {MIN_INTERVAL_SECS} and {MAX_INTERVAL_SECS} seconds")
        })
}

fn parse_needle(input: &str) -> Result<String, String> {
    validate_needle(input).map_err(|e| e.to_string())?;
    Ok(input.to_owned())
}

fn validate_needle(value: &str) -> Result<()> {
    ensure!(
        (1..=512).contains(&value.len())
            && !value.trim().is_empty()
            && !value.chars().any(char::is_control),
        "use 1 to 512 bytes of public single-line text for --contains"
    );
    Ok(())
}

fn validate_pointer(pointer: &str) -> Result<()> {
    ensure!(
        pointer.len() <= 512
            && !pointer.chars().any(char::is_control)
            && (pointer.is_empty() || pointer.starts_with('/')),
        "JSON pointer must be empty or start with '/'"
    );
    Ok(())
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Args)]
#[serde(deny_unknown_fields)]
pub struct HttpJson {
    /// Public HTTPS URL with no credentials, fragment or private host.
    #[arg(long, value_name = "URL")]
    pub url: String,
    /// Optional RFC 6901 JSON Pointer (for example /0/version) to narrow comparison.
    #[arg(long, value_name = "POINTER")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<String>,
    /// Public single-line text to detect in the selected JSON value.
    /// Omit to trigger on any change from the baseline digest.
    #[arg(long, value_name = "TEXT", value_parser = parse_needle)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
    /// Compare --contains without ASCII/Unicode case sensitivity.
    #[arg(long)]
    #[serde(default)]
    pub ignore_case: bool,
    /// Polling interval (300s to 7d, default 1h).
    #[arg(long, default_value = "1h", value_parser = parse_interval)]
    pub interval: u64,
    /// Also fire immediately when --contains already matches on registration.
    #[arg(long)]
    #[serde(default)]
    pub existing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    pub url: String,
    pub authority: String,
    pub host: String,
    pub port: u16,
}

pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    // Reject unspecified, RFC 1918 private, CGNAT, loopback, link-local,
    // documentation, benchmarking, multicast, reserved and broadcast blocks.
    if ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || a == 0
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 240
    {
        return false;
    }
    true
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_public_v4(mapped);
    }
    let seg = ip.segments();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || (seg[0] & 0xfe00) == 0xfc00
        || (seg[0] & 0xffc0) == 0xfe80
        || (seg[0] == 0x2001 && seg[1] == 0x0db8))
}

pub fn parse_public_https_url(raw: &str) -> Result<ParsedUrl> {
    if raw.len() > 2048 || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(permanent("invalid HTTPS URL"));
    }
    if raw.contains('\\') || raw.contains('#') {
        return Err(permanent("URL must not contain backslashes or fragments"));
    }
    let rest = raw
        .strip_prefix("https://")
        .ok_or_else(|| permanent("only public https:// URLs are supported"))?;
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') {
        return Err(permanent("URL must not contain credentials or empty host"));
    }
    let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let close = after_bracket
            .find(']')
            .ok_or_else(|| permanent("invalid IPv6 host"))?;
        let lit = &after_bracket[..close];
        let ip: Ipv6Addr = lit.parse().map_err(|_| permanent("invalid IPv6 literal"))?;
        if !is_public_v6(ip) {
            return Err(permanent("private or reserved IPv6 hosts are blocked"));
        }
        let tail = &after_bracket[close + 1..];
        let port = if tail.is_empty() {
            443
        } else if let Some(p) = tail.strip_prefix(':') {
            p.parse::<u16>()
                .ok()
                .filter(|v| *v > 0)
                .ok_or_else(|| permanent("invalid port"))?
        } else {
            return Err(permanent("invalid IPv6 authority"));
        };
        (lit.to_ascii_lowercase(), port)
    } else {
        let (h, p) = match authority.rsplit_once(':') {
            Some((h, p)) => (
                h,
                p.parse::<u16>()
                    .ok()
                    .filter(|v| *v > 0)
                    .ok_or_else(|| permanent("invalid port"))?,
            ),
            None => (authority, 443),
        };
        let normalized = h.trim_end_matches('.').to_ascii_lowercase();
        if normalized.is_empty()
            || normalized == "localhost"
            || normalized.ends_with(".localhost")
            || normalized.ends_with(".local")
            || !normalized
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            return Err(permanent("invalid or local host"));
        }
        if let Ok(ip) = normalized.parse::<IpAddr>()
            && !is_public_ip(ip)
        {
            return Err(permanent("private or reserved IP hosts are blocked"));
        }
        (normalized, p)
    };
    Ok(ParsedUrl {
        url: raw.to_owned(),
        authority: authority.to_owned(),
        host,
        port,
    })
}

fn resolve_public_ip(parsed: &ParsedUrl) -> Result<IpAddr> {
    if let Ok(ip) = parsed.host.parse::<IpAddr>() {
        if !is_public_ip(ip) {
            return Err(permanent("private or reserved IP hosts are blocked"));
        }
        return Ok(ip);
    }
    let addrs = (parsed.host.as_str(), parsed.port)
        .to_socket_addrs()
        .context("DNS resolution failed")?;
    let mut chosen = None;
    for addr in addrs {
        let ip = addr.ip();
        if !is_public_ip(ip) {
            return Err(permanent("host resolved to a private or reserved address"));
        }
        if chosen.is_none() {
            chosen = Some(ip);
        }
    }
    chosen.context("host resolved to no addresses")
}

fn sanitize_header(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_HEADER_BYTES
        || !trimmed.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

#[derive(Debug, PartialEq, Eq)]
struct CurlResponse {
    status: u16,
    redirect_url: String,
    etag: Option<String>,
    last_modified: Option<String>,
    body: Vec<u8>,
}

fn parse_curl_meta(meta: &str, body: Vec<u8>) -> Result<CurlResponse> {
    let mut parts = meta.splitn(4, '\t');
    let status = parts
        .next()
        .unwrap_or_default()
        .trim()
        .parse::<u16>()
        .context("invalid HTTP status from curl")?;
    let redirect_url = parts.next().unwrap_or_default().trim().to_owned();
    let etag = parts.next().and_then(sanitize_header);
    let last_modified = parts.next().and_then(sanitize_header);
    Ok(CurlResponse {
        status,
        redirect_url,
        etag,
        last_modified,
        body,
    })
}

fn resolve_redirect(base: &ParsedUrl, location: &str) -> Result<String> {
    if location.is_empty() {
        return Err(permanent("redirect without destination URL"));
    }
    if location.starts_with("https://") {
        parse_public_https_url(location)?;
        return Ok(location.to_owned());
    }
    if location.starts_with('/') && !location.starts_with("//") {
        let joined = format!("https://{}{location}", base.authority);
        parse_public_https_url(&joined)?;
        return Ok(joined);
    }
    Err(permanent("disallowed redirect target"))
}

fn run_curl(parsed: &ParsedUrl, ip: IpAddr, cond: Option<&Checkpoint>) -> Result<CurlResponse> {
    let mut cmd = Command::new(CURL_BIN);
    cmd.env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args([
            "--silent",
            "--disable",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--max-time",
            "15",
            "--connect-timeout",
            "8",
            "--max-filesize",
            "2097152",
            "--no-location",
            "--header",
            "Accept: application/json",
            "--user-agent",
            "agent-wake-http-json/1.9",
            "--resolve",
        ])
        .arg(format!("{}:{}:{}", parsed.host, parsed.port, ip));
    if let Some(cp) = cond {
        if let Some(etag) = cp.etag.as_deref().and_then(sanitize_header) {
            cmd.arg("--header").arg(format!("If-None-Match: {etag}"));
        }
        if let Some(lm) = cp.last_modified.as_deref().and_then(sanitize_header) {
            cmd.arg("--header").arg(format!("If-Modified-Since: {lm}"));
        }
    }
    cmd.args([
        "--write-out",
        "%{stderr}%{http_code}\t%{redirect_url}\t%header{etag}\t%header{last-modified}",
        "--",
    ])
    .arg(&parsed.url);

    let mut child = cmd.spawn().context("failed to execute /usr/bin/curl")?;
    let body_cap = MAX_BODY_BYTES + 1;
    let mut body = Vec::new();
    let read_body = child
        .stdout
        .take()
        .context("missing curl stdout")?
        .take(body_cap as u64)
        .read_to_end(&mut body);
    if read_body.is_err() || body.len() >= body_cap {
        let _ = child.kill();
        let _ = child.wait();
        bail!("HTTP response exceeded size limit or read failed");
    }
    let mut meta = Vec::new();
    let read_meta = child
        .stderr
        .take()
        .context("missing curl stderr")?
        .take((MAX_META_BYTES + 1) as u64)
        .read_to_end(&mut meta);
    if read_meta.is_err() || meta.len() > MAX_META_BYTES {
        let _ = child.kill();
        let _ = child.wait();
        bail!("curl metadata exceeded limit or read failed");
    }
    let status = child.wait().context("failed waiting for curl")?;
    if !status.success() {
        bail!("curl request failed");
    }
    let meta_str = std::str::from_utf8(&meta).context("invalid curl metadata")?;
    parse_curl_meta(meta_str, body)
}

enum FetchOutcome {
    NotModified,
    Ok {
        body: Vec<u8>,
        checkpoint: Checkpoint,
    },
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn evaluate(
    body: &[u8],
    pointer: Option<&str>,
    contains: Option<&str>,
    ignore_case: bool,
) -> Result<(String, bool)> {
    let root: Value = serde_json::from_slice(body).context("response is not valid JSON")?;
    let serialized = match pointer {
        Some(ptr) if !ptr.is_empty() => match root.pointer(ptr) {
            Some(selected) => serde_json::to_string(selected)?,
            None => String::new(),
        },
        _ => serde_json::to_string(&root)?,
    };
    let digest = fingerprint(&serialized);
    let matched = match contains {
        Some(needle) if ignore_case => serialized.to_lowercase().contains(&needle.to_lowercase()),
        Some(needle) => serialized.contains(needle),
        None => true,
    };
    Ok((digest, matched))
}

impl HttpJson {
    pub fn normalize(&mut self) -> Result<()> {
        self.url = self.url.trim().to_owned();
        self.validate()
    }

    pub fn validate(&self) -> Result<()> {
        parse_public_https_url(&self.url)?;
        if let Some(ptr) = &self.pointer {
            validate_pointer(ptr)?;
        }
        if let Some(needle) = &self.contains {
            validate_needle(needle)?;
        }
        ensure!(
            (MIN_INTERVAL_SECS..=MAX_INTERVAL_SECS).contains(&self.interval),
            "interval must be between {MIN_INTERVAL_SECS} and {MAX_INTERVAL_SECS} seconds"
        );
        Ok(())
    }

    pub fn binding(&self) -> String {
        fingerprint(&format!(
            "http-json-v1\0{}\0{}\0{}\0{}",
            self.url,
            self.pointer.as_deref().unwrap_or(""),
            self.contains.as_deref().unwrap_or(""),
            self.ignore_case
        ))
    }

    fn fetch(&self, cond: Option<&Checkpoint>) -> Result<FetchOutcome> {
        let mut current = self.url.clone();
        for hop in 0..=MAX_REDIRECTS {
            let parsed = parse_public_https_url(&current)?;
            let ip = resolve_public_ip(&parsed)?;
            let resp = run_curl(&parsed, ip, if hop == 0 { cond } else { None })?;
            match resp.status {
                304 => return Ok(FetchOutcome::NotModified),
                200..=299 => {
                    return Ok(FetchOutcome::Ok {
                        body: resp.body,
                        checkpoint: Checkpoint {
                            etag: resp.etag,
                            last_modified: resp.last_modified,
                        },
                    });
                }
                301 | 302 | 303 | 307 | 308 => {
                    if hop == MAX_REDIRECTS {
                        return Err(permanent("too many redirects"));
                    }
                    current = resolve_redirect(&parsed, &resp.redirect_url)?;
                }
                code => bail!("HTTP status {code}"),
            }
        }
        Err(permanent("too many redirects"))
    }

    pub fn snapshot(&self) -> Result<Cursor> {
        self.validate()?;
        let outcome = self.fetch(None)?;
        let FetchOutcome::Ok { body, checkpoint } = outcome else {
            bail!("unexpected 304 on baseline fetch");
        };
        let (digest, matched) = evaluate(
            &body,
            self.pointer.as_deref(),
            self.contains.as_deref(),
            self.ignore_case,
        )?;
        let stamp = match &self.contains {
            Some(_) if matched && self.existing => "existing".to_owned(),
            Some(_) if matched => format!("present:{digest}"),
            Some(_) => format!("absent:{digest}"),
            None => format!("digest:{digest}"),
        };
        Ok(Cursor {
            position: unix_now(),
            binding: self.binding(),
            stamp,
            last: Some(digest),
            http: Some(Box::new(checkpoint)),
            ..Default::default()
        })
    }

    pub fn check(&self, cur: &mut Cursor) -> Result<bool> {
        self.validate()?;
        ensure!(cur.binding == self.binding(), "http-json binding changed");
        let outcome = self.fetch(cur.http.as_deref())?;
        let now = unix_now();
        let (body, checkpoint) = match outcome {
            FetchOutcome::NotModified => {
                cur.position = now;
                return Ok(false);
            }
            FetchOutcome::Ok { body, checkpoint } => (body, checkpoint),
        };
        let (digest, matched) = evaluate(
            &body,
            self.pointer.as_deref(),
            self.contains.as_deref(),
            self.ignore_case,
        )?;
        cur.position = now;
        cur.http = Some(Box::new(checkpoint));
        let fired = match &self.contains {
            Some(_) => {
                let was_existing = cur.stamp == "existing";
                let was_absent = cur.stamp.starts_with("absent:");
                cur.stamp = if matched {
                    format!("present:{digest}")
                } else {
                    format!("absent:{digest}")
                };
                matched && (was_existing || was_absent)
            }
            None => {
                let next = format!("digest:{digest}");
                let changed = cur.stamp != next;
                cur.stamp = next;
                changed
            }
        };
        cur.last = Some(digest);
        Ok(fired)
    }

    pub fn remaining_seconds(&self, cur: &Cursor, now: i64) -> i64 {
        if cur.stamp == "existing" {
            return 0;
        }
        cur.position
            .saturating_add(self.interval as i64)
            .saturating_sub(now)
            .max(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_validation_blocks_non_https_creds_and_private_hosts() {
        assert!(parse_public_https_url("https://antigravity.google/api/releases.json").is_ok());
        assert!(parse_public_https_url("https://example.com:8443/v1/status?a=1").is_ok());
        for bad in [
            "http://example.com/a.json",
            "file:///etc/passwd",
            "https://user:pass@example.com/a.json",
            "https://example.com/a.json#frag",
            "https://localhost/a.json",
            "https://sub.localhost/a.json",
            "https://printer.local/a.json",
            "https://127.0.0.1/a.json",
            "https://10.0.0.1/a.json",
            "https://172.16.0.5/a.json",
            "https://192.168.1.1/a.json",
            "https://169.254.169.254/latest/meta-data",
            "https://100.64.0.1/a.json",
            "https://[::1]/a.json",
            "https://[fc00::1]/a.json",
            "https://[fe80::1]/a.json",
            "https://[::ffff:127.0.0.1]/a.json",
            "https://example.com/a\\b",
            "https://example.com/bad url",
        ] {
            let err = parse_public_https_url(bad).unwrap_err();
            assert!(
                is_permanent(&err),
                "expected permanent error for {bad}: {err}"
            );
        }
    }

    #[test]
    fn public_ip_filters_reserved_blocks() {
        assert!(is_public_ip("8.8.8.8".parse().unwrap()));
        assert!(is_public_ip("2606:4700:4700::1111".parse().unwrap()));
        assert!(!is_public_ip("198.51.100.1".parse().unwrap()));
        assert!(!is_public_ip("203.0.113.9".parse().unwrap()));
        assert!(!is_public_ip("2001:db8::1".parse().unwrap()));
        assert!(!is_public_ip("224.0.0.1".parse().unwrap()));
    }

    #[test]
    fn curl_meta_parses_fields_and_sanitizes_headers() {
        let resp = parse_curl_meta(
            "200\t\t\"abc-123\"\tWed, 21 Dec 2026 20:00:00 GMT",
            b"{\"ok\":true}".to_vec(),
        )
        .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"{\"ok\":true}");
        assert_eq!(resp.etag.as_deref(), Some("\"abc-123\""));
        assert_eq!(
            resp.last_modified.as_deref(),
            Some("Wed, 21 Dec 2026 20:00:00 GMT")
        );

        let resp2 = parse_curl_meta("200\t\tbad\r\ninject\t", b"{}".to_vec()).unwrap();
        assert_eq!(resp2.etag, None);

        let resp3 = parse_curl_meta("304\t\t\t", Vec::new()).unwrap();
        assert_eq!(resp3.status, 304);
        assert!(resp3.body.is_empty());
    }

    #[test]
    fn redirect_blocks_downgrade_and_protocol_relative() {
        let base = parse_public_https_url("https://example.com/api/v1").unwrap();
        assert_eq!(
            resolve_redirect(&base, "/api/v2").unwrap(),
            "https://example.com/api/v2"
        );
        assert_eq!(
            resolve_redirect(&base, "https://cdn.example.com/v2").unwrap(),
            "https://cdn.example.com/v2"
        );
        assert!(resolve_redirect(&base, "http://example.com/v2").is_err());
        assert!(resolve_redirect(&base, "//evil.example/v2").is_err());
        assert!(resolve_redirect(&base, "https://127.0.0.1/admin").is_err());
    }

    #[test]
    fn json_pointer_and_contains_evaluate_correctly() {
        let body = br#"{"releases":[{"model":"Claude Opus 5.5"},{"model":"Gemini Helium"}]}"#;
        let (d1, m1) = evaluate(body, Some("/releases"), Some("opus 5.6"), true).unwrap();
        assert!(!m1);
        let (d2, m2) = evaluate(body, Some("/releases/0/model"), Some("Opus 5.5"), false).unwrap();
        assert!(m2);
        assert_ne!(d1, d2);
        let (_, m3) = evaluate(body, Some("/releases/0/model"), Some("opus 5.5"), false).unwrap();
        assert!(!m3);
        let (_, m4) = evaluate(body, Some("/releases/0/model"), Some("opus 5.5"), true).unwrap();
        assert!(m4);
        let (d5, m5) = evaluate(body, Some("/missing"), Some("anything"), false).unwrap();
        assert!(!m5);
        assert_eq!(d5, fingerprint(""));
    }

    #[test]
    fn interval_parser_enforces_bounds() {
        assert_eq!(parse_interval("5m").unwrap(), 300);
        assert_eq!(parse_interval("1h").unwrap(), 3600);
        assert_eq!(parse_interval("7d").unwrap(), 604_800);
        assert!(parse_interval("60s").is_err());
        assert!(parse_interval("8d").is_err());
    }
}
