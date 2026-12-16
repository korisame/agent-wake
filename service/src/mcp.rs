//! Scoped stdio adapter. IDs and deadlines come from the trusted launcher.
//! The client has no ability to enumerate, create, change or close watches.
use super::{Events, File, Store, scope::Scope};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::time::{Duration, Instant};

const NAME: &str = "wait_for_event";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MODERN: &str = "2026-07-28";
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CAPS: &str = "io.modelcontextprotocol/clientCapabilities";
const FRAME_LIMIT: usize = 64 * 1024;

#[derive(Default, PartialEq)]
enum Era {
    #[default]
    New,
    Initializing,
    Legacy,
    Modern,
}

struct Request {
    id: Value,
    expiry: Instant,
}
struct Server {
    era: Era,
    timeout: Duration,
    pending: Option<Request>,
}
fn info() -> Value {
    json!({"name":"agent-wake","version":env!("CARGO_PKG_VERSION")})
}
fn error(id: &Value, code: i64, msg: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}})
}
fn success(id: &Value, mut result: Value, modern: bool) -> Value {
    if modern {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({"io.modelcontextprotocol/serverInfo":info()});
    }
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn invalid() -> Value {
    error(&Value::Null, -32600, "Invalid request")
}
impl Server {
    fn handle(&mut self, msg: &Value) -> Option<Value> {
        let Some(method) = msg["method"].as_str() else {
            return Some(invalid());
        };
        if msg["jsonrpc"] != "2.0" {
            return Some(invalid());
        }
        let params = &msg["params"];
        let Some(id) = msg.get("id") else {
            match method {
                "notifications/initialized" if self.era == Era::Initializing => {
                    self.era = Era::Legacy
                }
                "notifications/cancelled"
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|p| p.id == params["requestId"]) =>
                {
                    self.pending = None
                }
                _ => (),
            }
            return None;
        };
        if !(id.is_i64() || id.is_u64() || id.as_str().is_some_and(|s| s.len() <= 256))
            || self.pending.as_ref().is_some_and(|p| p.id == *id)
        {
            return Some(invalid());
        }
        let bad = || Some(error(id, -32602, "Invalid parameters"));
        if msg.get("params").is_some() && !params.is_object() {
            return bad();
        }
        let meta = &params["_meta"];
        let modern = meta.get(VERSION).is_some();
        if method == "initialize" && self.era == Era::New && !modern {
            let Some(v) = params["protocolVersion"].as_str() else {
                return bad();
            };
            let version = if LEGACY.contains(&v) { v } else { LEGACY[0] };
            self.era = Era::Initializing;
            return Some(success(
                id,
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":info()}),
                false,
            ));
        }
        if modern && matches!(self.era, Era::New | Era::Modern) {
            if meta[VERSION] != MODERN {
                let mut v = error(id, -32022, "Unsupported protocol version");
                v["error"]["data"] = json!({"supported":[MODERN],"requested":meta[VERSION]});
                return Some(v);
            }
            if !meta[CAPS].is_object() {
                return bad();
            }
            self.era = Era::Modern;
        } else if modern || self.era == Era::Modern {
            return bad();
        } else if method != "ping" && self.era != Era::Legacy {
            return Some(error(id, -32600, "Initialize the stdio client first"));
        }
        let result = match method {
            "server/discover" if modern => {
                json!({"supportedVersions":[MODERN],"capabilities":{"tools":{}},"ttlMs":0,"cacheScope":"private"})
            }
            "ping" => json!({}),
            "tools/list" => {
                if !params["cursor"].is_null() {
                    return bad();
                }
                let mut list = json!({"tools":[{
                    "name":NAME,
                    "description":"Wait once for the configured local event or set. Verify matched results at their sources. A timeout does not cancel any watch.",
                    "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
                    "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
                }]});
                if modern {
                    list["cacheScope"] = json!("private");
                    list["ttlMs"] = json!(0)
                }
                list
            }
            "tools/call" => {
                if params["name"] != NAME
                    || params
                        .get("arguments")
                        .is_some_and(|a| !a.as_object().is_some_and(|o| o.is_empty()))
                {
                    return bad();
                }
                if self.pending.is_some() {
                    return Some(error(id, -32600, "One wait is already in progress"));
                }
                self.pending = Some(Request {
                    id: id.clone(),
                    expiry: Instant::now() + self.timeout,
                });
                return None;
            }
            _ => return Some(error(id, -32601, "Method not found")),
        };
        Some(success(id, result, modern))
    }

    fn result(
        &mut self,
        store: &Store,
        scope: &Scope,
        events: &mut Events,
    ) -> Result<Option<Value>> {
        let Some(request) = &self.pending else {
            return Ok(None);
        };
        let Some(report) = scope.result(store, events, request.expiry)? else {
            return Ok(None);
        };
        let data = json!({"content":[{"type":"text","text":report.to_string()}],"isError":report["state"]!="matched"});
        let reply = success(&request.id, data, self.era == Era::Modern);
        self.pending = None;
        Ok(Some(reply))
    }
}
fn ready(input: &File) -> io::Result<bool> {
    let mut fd = libc::pollfd {
        fd: input.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd lives for this nonblocking readiness check on the stdin duplicate.
    let n = unsafe { libc::poll(&mut fd, 1, 0) };
    if n < 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::Interrupted {
            return Ok(false);
        }
        return Err(e);
    }
    Ok(n > 0)
}
#[derive(Clone, Copy, clap::ValueEnum)]
pub(super) enum Client {
    /// One TOML override, suitable as a single argument to codex -c.
    Codex,
    /// Local mcp_config.json for an isolated Antigravity workspace.
    Agy,
    /// JSON for Claude Code --mcp-config.
    Claude,
    /// JSON, also valid YAML, for a dedicated Hermes profile.
    Hermes,
    /// Inline TOML for Grok Build's config.toml.
    Grok,
    /// Gemini CLI settings.json fragment, scoped to wait_for_event.
    Gemini,
    /// JSON for GitHub Copilot CLI --additional-mcp-config.
    Copilot,
    /// OpenCode v1 local server (mcp.agent_wake).
    #[value(name = "opencode-v1")]
    OpencodeV1,
    /// OpenCode v2 local server (mcp.servers.agent_wake).
    #[value(name = "opencode-v2")]
    OpencodeV2,
    /// Minimal mcpServers JSON for clients with a command and separate args.
    Stdio,
}

fn config(client: Client, scope: &Scope, timeout: Duration) -> Result<String> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let path = exe
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("UTF-8 path required"))?;
    // Keep the command literal even in clients that expand environment
    // references in config. Every server argument is a separate token.
    ensure!(
        !path.contains('$') && !path.chars().any(char::is_control),
        "use an executable path without variables or control characters"
    );
    let seconds = timeout.as_secs();
    let outer = seconds + 15;
    let args = scope.args(seconds);
    let entry = || json!({"command":path,"args":args});
    let out = match client {
        Client::Codex | Client::Grok => {
            // JSON string escaping is valid TOML here (no control characters).
            return Ok(format!(
                "mcp_servers.agent_wake={{command={},args={args},tool_timeout_sec={outer}}}",
                json!(path)
            ));
        }
        Client::Hermes => {
            let mut entry = entry();
            entry["timeout"] = json!(outer);
            json!({"mcp_servers":{"agent_wake":entry}})
        }
        Client::OpencodeV1 | Client::OpencodeV2 => {
            // OpenCode interpolates {env:...} and {file:...} in JSON values.
            ensure!(
                !path.contains("{env:") && !path.contains("{file:"),
                "use an executable path without OpenCode substitutions"
            );
            let mut command = args;
            command
                .as_array_mut()
                .context("missing argument list")?
                .insert(0, json!(path));
            let millis = outer * 1000;
            if matches!(client, Client::OpencodeV1) {
                json!({"mcp":{"agent_wake":{"type":"local","command":command,"timeout":millis}}})
            } else {
                json!({"mcp":{"servers":{"agent_wake":{
                    "type":"local","command":command,"codemode":false,"timeout":{"execution":millis}
                }}}})
            }
        }
        Client::Agy | Client::Claude | Client::Stdio | Client::Gemini | Client::Copilot => {
            let mut entry = entry();
            match client {
                Client::Agy => entry["timeoutSeconds"] = json!(outer),
                Client::Gemini => {
                    entry["includeTools"] = json!([NAME]);
                    entry["timeout"] = json!(outer * 1000);
                }
                Client::Copilot => {
                    entry["type"] = json!("stdio");
                    entry["tools"] = json!([NAME]);
                }
                _ => {}
            }
            json!({"mcpServers":{"agent_wake":entry}})
        }
    };
    Ok(out.to_string())
}

fn read_interruptible(input: &mut impl Read, buffer: &mut [u8]) -> io::Result<Option<usize>> {
    match input.read(buffer) {
        Ok(n) => Ok(Some(n)),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) fn serve(
    store: &Store,
    scope: Scope,
    timeout: Duration,
    print: Option<Client>,
) -> Result<()> {
    scope.validate(store)?;
    if let Some(client) = print {
        output!("{}", config(client, &scope, timeout)?);
        return Ok(());
    }
    let mut server = Server {
        era: Era::New,
        pending: None,
        timeout,
    };
    let mut input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut out = io::stdout().lock();
    let mut buffer = [0; 8192];
    let mut line = Vec::new();
    loop {
        // Register before reading state. The same kqueue observes cancellation,
        // client EOF, and atomic replacement of a watch or its result.
        let mut events = Events::new()?;
        events.readable(&input)?;
        if ready(&input)? {
            let Some(n) = read_interruptible(&mut input, &mut buffer)? else {
                continue;
            };
            if n == 0 {
                return Ok(());
            }
            for &byte in &buffer[..n] {
                if byte != b'\n' {
                    ensure!(line.len() < FRAME_LIMIT, "MCP input limit exceeded");
                    line.push(byte);
                    continue;
                }
                let reply = match serde_json::from_slice::<Value>(&line) {
                    Ok(msg) => server.handle(&msg),
                    Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
                };
                line.clear();
                if let Some(v) = reply {
                    writeln!(out, "{v}")?
                }
            }
        }
        if let Some(v) = server.result(store, &scope, &mut events)? {
            writeln!(out, "{v}")?;
        }
        out.flush()?;
        if ready(&input)? {
            continue;
        }
        let sleep = server
            .pending
            .as_ref()
            .map_or(Duration::from_secs(30 * 86400), |p| {
                p.expiry.saturating_duration_since(Instant::now())
            });
        events.wait(sleep)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FlakyReader {
        interrupts: usize,
        payload: &'static [u8],
    }
    impl Read for FlakyReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.interrupts > 0 {
                self.interrupts -= 1;
                return Err(io::Error::new(io::ErrorKind::Interrupted, "signal"));
            }
            let n = self.payload.len().min(buf.len());
            buf[..n].copy_from_slice(&self.payload[..n]);
            self.payload = &self.payload[n..];
            Ok(n)
        }
    }

    #[test]
    fn read_interruptible_retries_eintr_without_failing() -> Result<()> {
        let mut reader = FlakyReader {
            interrupts: 2,
            payload: b"{\"jsonrpc\":\"2.0\"}\n",
        };
        let mut buf = [0u8; 64];
        assert_eq!(read_interruptible(&mut reader, &mut buf)?, None);
        assert_eq!(read_interruptible(&mut reader, &mut buf)?, None);
        let n = read_interruptible(&mut reader, &mut buf)?.unwrap();
        assert_eq!(&buf[..n], b"{\"jsonrpc\":\"2.0\"}\n");
        assert_eq!(read_interruptible(&mut reader, &mut buf)?, Some(0));
        Ok(())
    }
}
