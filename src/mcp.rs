//! MCP client: holds a real connection in real time.
//! Stdio: spawns the server and keeps it alive (reader thread, request
//! timeout, stderr captured to a log file). HTTP: held Streamable HTTP
//! session — one initialize, session id kept, token refreshable.
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

pub struct StdioConn {
    pub name: String,
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: i64,
    pub timeout_secs: u64,
}

fn default_timeout() -> u64 {
    std::env::var("GROK_MCP_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60)
}

impl StdioConn {
    pub fn spawn(name: &str, command: &[String]) -> Result<Self, String> {
        Self::spawn_full(name, command, &[], None)
    }

    /// Spawn with env values (already resolved by the caller from env-var
    /// names — values never come from bots.json) and an optional stderr
    /// log file. Stdout is drained by a reader thread so requests can
    /// time out instead of blocking forever on a hung server.
    pub fn spawn_full(
        name: &str,
        command: &[String],
        env: &[(String, String)],
        stderr_log: Option<PathBuf>,
    ) -> Result<Self, String> {
        if command.is_empty() {
            return Err("empty MCP command".into());
        }
        let mut cmd = Command::new(&command[0]);
        cmd.args(&command[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", command[0]))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        if let Some(stderr) = child.stderr.take() {
            let log_path = stderr_log.clone();
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                let mut file = log_path.as_ref().and_then(|p| {
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(p)
                        .ok()
                });
                for line in reader.lines() {
                    let Ok(line) = line else { break };
                    if let Some(f) = file.as_mut() {
                        let _ = writeln!(f, "{line}");
                    }
                }
            });
        }
        let (tx, rx) = channel::<String>();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        let mut conn = Self {
            name: name.to_string(),
            child,
            stdin,
            lines: rx,
            next_id: 1,
            timeout_secs: default_timeout(),
        };
        conn.request(
            "initialize",
            serde_json::json!({"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"mcprs","version":"0.8.0"}}),
        )?;
        conn.notify("notifications/initialized", serde_json::json!({}))?;
        Ok(conn)
    }

    fn send_line(&mut self, v: &serde_json::Value) -> Result<(), String> {
        let line = serde_json::to_string(v).map_err(|e| format!("{e}"))?;
        writeln!(self.stdin, "{line}").map_err(|e| format!("write failed: {e}"))?;
        self.stdin
            .flush()
            .map_err(|e| format!("flush failed: {e}"))?;
        Ok(())
    }
    fn notify(&mut self, method: &str, params: serde_json::Value) -> Result<(), String> {
        self.send_line(&serde_json::json!({"jsonrpc":"2.0","method":method,"params":params}))
    }
    pub fn request(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send_line(
            &serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )?;
        let deadline = Instant::now() + Duration::from_secs(self.timeout_secs.max(1));
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "MCP server {} timed out after {}s on {method} (checked stderr log if configured)",
                    self.name, self.timeout_secs
                ));
            }
            match self.lines.recv_timeout(remaining) {
                Ok(line) => {
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
                        continue;
                    };
                    if v.get("id").and_then(|x| x.as_i64()) != Some(id) {
                        continue; // notifications / other ids
                    }
                    if let Some(err) = v.get("error") {
                        return Err(format!("MCP error: {err}"));
                    }
                    return Ok(v.get("result").cloned().unwrap_or(serde_json::Value::Null));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    return Err(format!(
                        "MCP server {} timed out after {}s on {method}",
                        self.name, self.timeout_secs
                    ));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(format!("MCP server {} closed the connection", self.name));
                }
            }
        }
    }
    pub fn list_tools(&mut self) -> Result<serde_json::Value, String> {
        let mut all: Vec<serde_json::Value> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut params = serde_json::json!({});
            if let Some(c) = &cursor {
                params["cursor"] = serde_json::Value::String(c.clone());
            }
            let r = self.request("tools/list", params)?;
            if let Some(arr) = r.get("tools").and_then(|t| t.as_array()) {
                all.extend(arr.iter().cloned());
            }
            match r.get("nextCursor").and_then(|c| c.as_str()) {
                Some(c) if !c.is_empty() => cursor = Some(c.to_string()),
                _ => break,
            }
            if all.len() > 5000 {
                break;
            }
        }
        Ok(serde_json::Value::Array(all))
    }
    pub fn call_tool(&mut self, tool: &str, args: &serde_json::Value) -> Result<String, String> {
        let r = self.request(
            "tools/call",
            serde_json::json!({"name":tool,"arguments":args}),
        )?;
        if r.get("isError").and_then(|v| v.as_bool()) == Some(true) {
            return Err(format!("tool error: {}", result_to_text(&r)));
        }
        Ok(result_to_text(&r))
    }
    pub fn ping(&mut self) -> Result<(), String> {
        self.request("ping", serde_json::json!({})).map(|_| ())
    }
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for StdioConn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn result_to_text(r: &serde_json::Value) -> String {
    // Structured content wins when present (MCP 2025-03-26).
    if let Some(sc) = r.get("structuredContent") {
        if !sc.is_null() {
            return serde_json::to_string_pretty(sc).unwrap_or_else(|_| sc.to_string());
        }
    }
    if let Some(arr) = r.get("content").and_then(|c| c.as_array()) {
        let parts: Vec<String> = arr
            .iter()
            .filter_map(|c| {
                c.get("text")
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    serde_json::to_string_pretty(r).unwrap_or_else(|_| r.to_string())
}

#[allow(dead_code)]
pub fn http_request(
    url: &str,
    token: Option<&str>,
    method: &str,
    params: serde_json::Value,
    id: i64,
) -> Result<serde_json::Value, String> {
    let mut req = ureq::post(url)
        .set("Accept", "application/json, text/event-stream")
        .set("MCP-Protocol-Version", "2024-11-05");
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    let body = req
        .send_json(serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
        .map_err(|e| format!("MCP HTTP failed: {e}"))?
        .into_string()
        .map_err(|e| format!("{e}"))?;
    parse_http_body(&body, id)
}

pub fn parse_http_body(body: &str, id: i64) -> Result<serde_json::Value, String> {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body.trim()) {
        if let Some(err) = v.get("error") {
            return Err(format!("MCP error: {err}"));
        }
        return Ok(v.get("result").cloned().unwrap_or(serde_json::Value::Null));
    }
    // SSE form: pick the data line whose id matches.
    let mut fallback = None;
    for line in body.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(data.trim()) else {
            continue;
        };
        if v.get("id").and_then(|x| x.as_i64()) == Some(id) {
            if let Some(err) = v.get("error") {
                return Err(format!("MCP error: {err}"));
            }
            return Ok(v.get("result").cloned().unwrap_or(serde_json::Value::Null));
        }
        fallback = Some(v);
    }
    if let Some(v) = fallback {
        return Ok(v.get("result").cloned().unwrap_or(serde_json::Value::Null));
    }
    Err(format!(
        "cannot parse MCP reply: {}",
        body.chars().take(200).collect::<String>()
    ))
}

pub fn http_list_tools(url: &str, token: Option<&str>) -> Result<serde_json::Value, String> {
    let mut conn = HttpConn::connect(url, token)?;
    conn.list_tools()
}

pub fn http_call_tool(
    url: &str,
    token: Option<&str>,
    tool: &str,
    args: &serde_json::Value,
) -> Result<String, String> {
    let mut conn = HttpConn::connect(url, token)?;
    conn.call_tool(tool, args)
}

/// Held Streamable HTTP session: one initialize, the session id is kept and
/// sent on every later call, exactly as the MCP spec requires.
pub struct HttpConn {
    url: String,
    pub token: Option<String>,
    session_id: Option<String>,
    next_id: i64,
    pub protocol: String,
}

pub struct HttpReply {
    pub result: serde_json::Value,
    pub session_id: Option<String>,
    #[allow(dead_code)]
    pub status: u16,
}

pub fn http_post(
    url: &str,
    token: Option<&str>,
    session: Option<&str>,
    payload: &serde_json::Value,
) -> Result<HttpReply, String> {
    let mut req = ureq::post(url)
        .set("Accept", "application/json, text/event-stream")
        .set("MCP-Protocol-Version", "2025-03-26");
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    if let Some(s) = session {
        req = req.set("Mcp-Session-Id", s);
    }
    let resp = req.send_json(payload.clone());
    match resp {
        Ok(r) => {
            let status = r.status();
            let session_id = r.header("Mcp-Session-Id").map(|s| s.to_string());
            let id = payload.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            if payload.get("id").is_none() {
                return Ok(HttpReply {
                    result: serde_json::Value::Null,
                    session_id,
                    status,
                });
            }
            let body = r.into_string().map_err(|e| format!("{e}"))?;
            Ok(HttpReply {
                result: parse_http_body(&body, id)?,
                session_id,
                status,
            })
        }
        Err(ureq::Error::Status(code, r)) => {
            let www = r.header("WWW-Authenticate").map(|s| s.to_string());
            let hint = www
                .as_deref()
                .map(|w| {
                    format!(
                        " www-authenticate: {}",
                        w.chars().take(160).collect::<String>()
                    )
                })
                .unwrap_or_default();
            let body = r.into_string().unwrap_or_default();
            let body: String = body.chars().take(220).collect();
            Err(format!("MCP HTTP {code}:{hint} body: {body}"))
        }
        Err(e) => Err(format!("MCP HTTP failed: {e}")),
    }
}

impl HttpConn {
    pub fn connect(url: &str, token: Option<&str>) -> Result<Self, String> {
        let mut conn = Self {
            url: url.to_string(),
            token: token.map(|s| s.to_string()),
            session_id: None,
            next_id: 1,
            protocol: "2025-03-26".into(),
        };
        let id = conn.next_id;
        conn.next_id += 1;
        let reply = http_post(
            url,
            conn.token.as_deref(),
            None,
            &serde_json::json!({"jsonrpc":"2.0","id":id,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"mcprs","version":"0.8.0"}}}),
        )?;
        if let Some(s) = reply.session_id {
            conn.session_id = Some(s);
        }
        if let Some(p) = reply.result.get("protocolVersion").and_then(|v| v.as_str()) {
            conn.protocol = p.to_string();
        }
        let _ = http_post(
            url,
            conn.token.as_deref(),
            conn.session_id.as_deref(),
            &serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{}}),
        );
        Ok(conn)
    }
    pub fn set_token(&mut self, token: Option<String>) {
        self.token = token;
    }
    pub fn request(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let reply = http_post(
            &self.url,
            self.token.as_deref(),
            self.session_id.as_deref(),
            &serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )?;
        if let Some(s) = reply.session_id {
            self.session_id = Some(s);
        }
        Ok(reply.result)
    }
    pub fn list_tools(&mut self) -> Result<serde_json::Value, String> {
        let mut all: Vec<serde_json::Value> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut params = serde_json::json!({});
            if let Some(c) = &cursor {
                params["cursor"] = serde_json::Value::String(c.clone());
            }
            let r = self.request("tools/list", params)?;
            if let Some(arr) = r.get("tools").and_then(|t| t.as_array()) {
                all.extend(arr.iter().cloned());
            }
            match r.get("nextCursor").and_then(|c| c.as_str()) {
                Some(c) if !c.is_empty() => cursor = Some(c.to_string()),
                _ => break,
            }
            if all.len() > 5000 {
                break;
            }
        }
        Ok(serde_json::Value::Array(all))
    }
    pub fn call_tool(&mut self, tool: &str, args: &serde_json::Value) -> Result<String, String> {
        let r = self.request(
            "tools/call",
            serde_json::json!({"name":tool,"arguments":args}),
        )?;
        if r.get("isError").and_then(|v| v.as_bool()) == Some(true) {
            return Err(format!("tool error: {}", result_to_text(&r)));
        }
        Ok(result_to_text(&r))
    }
    #[allow(dead_code)]
    pub fn has_session(&self) -> bool {
        self.session_id.is_some()
    }
}
