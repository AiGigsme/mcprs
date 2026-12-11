//! Generic MCP site builder: learn a new site from its MCP url and docs url.
use crate::{bots, home, oauth, save, Conn};
use grok_shared as cofi;

pub fn doc_hints(text: &str) -> Vec<String> {
    let keys = [
        "mcp",
        "oauth",
        "scope",
        "authenticat",
        "sign in",
        "api key",
        "token",
        "streamable",
        "stdio",
        "tool",
        "npx",
        "uvx",
        "command",
        "bearer",
    ];
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let low = line.to_lowercase();
        if keys.iter().any(|k| low.contains(k)) {
            let clean = line.trim().chars().take(180).collect::<String>();
            if !clean.is_empty() && !out.contains(&clean) {
                out.push(clean);
            }
        }
        if out.len() >= 12 {
            break;
        }
    }
    out
}

pub struct SitePlan {
    pub auth: String,
    pub scopes: String,
    pub report: String,
    pub kind: String,
}

pub fn analyze_site(mcp_url: &str, docs_url: &str) -> SitePlan {
    // A non-web address is a local stdio command, like: npx -y some-mcp-server
    if !mcp_url.starts_with("http://") && !mcp_url.starts_with("https://") {
        let mut lines = vec![format!("Command: {mcp_url}"), "Probe: this is a local stdio server, so no web login is needed. Keys go in the command's env when it asks for them.".to_string()];
        if !docs_url.is_empty() {
            lines.push(format!("Docs url: {docs_url}"));
            if let Ok(text) = cofi::read_page(docs_url) {
                for h in doc_hints(&text) {
                    lines.push(format!("  - {h}"));
                }
            }
        }
        lines.push("Login type chosen: none (stdio)".to_string());
        return SitePlan {
            auth: "none".into(),
            scopes: String::new(),
            report: lines.join("\n"),
            kind: "stdio".into(),
        };
    }
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("MCP url: {mcp_url}"));
    if !docs_url.is_empty() {
        lines.push(format!("Docs url: {docs_url}"));
        match cofi::read_page(docs_url) {
            Ok(text) => {
                let hints = doc_hints(&text);
                if hints.is_empty() {
                    lines.push("Docs: read, but no MCP or login lines stood out.".into());
                } else {
                    lines.push("Docs hints:".into());
                    for h in hints {
                        lines.push(format!("  - {h}"));
                    }
                }
            }
            Err(e) => lines.push(format!(
                "Docs: could not read them ({e}). I will still probe the MCP url."
            )),
        }
    }
    // Probe with no login: the answer tells us the login type.
    let probe = ureq::post(mcp_url).set("Accept", "application/json, text/event-stream")
        .send_json(serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"grok-connect-bot","version":"0.1.0"}}}));
    let (auth, scopes) = match probe {
        Ok(r) => {
            lines.push(format!(
                "Probe: the server answered {} with no login, so no login is needed.",
                r.status()
            ));
            ("none".to_string(), String::new())
        }
        Err(ureq::Error::Status(401, r)) => {
            let www = r.header("WWW-Authenticate").unwrap_or("").to_string();
            if www.contains("resource_metadata") {
                lines.push("Probe: it asks for OAuth sign-in (401 with login metadata).".into());
                match oauth::discover(mcp_url) {
                    Ok((_, _, _, scopes)) => {
                        lines.push(format!("Login scopes it wants: {scopes}"));
                        ("oauth".to_string(), scopes)
                    }
                    Err(e) => {
                        lines.push(format!("Login discovery did not finish: {e}. I will save it as OAuth and let login work it out."));
                        ("oauth".to_string(), String::new())
                    }
                }
            } else {
                lines.push(
                    "Probe: it asks for a token (401). Save a token source with login --token-env."
                        .into(),
                );
                ("token".to_string(), String::new())
            }
        }
        Err(ureq::Error::Status(code, _)) => {
            lines.push(format!("Probe: it answered {code} with no login. I will save it as OAuth and let login or tools confirm."));
            ("oauth".to_string(), String::new())
        }
        Err(e) => {
            lines.push(format!("Probe: could not reach it from here ({e}). I will still save it; tools will confirm on your terminal."));
            ("oauth".to_string(), String::new())
        }
    };
    lines.push(format!("Login type chosen: {auth}"));
    SitePlan {
        auth,
        scopes,
        report: lines.join("\n"),
        kind: "http".into(),
    }
}

pub fn save_site(
    bot_name: &str,
    name: &str,
    mcp_url: &str,
    docs_url: &str,
    plan: &SitePlan,
) -> Result<String, String> {
    let mut list = bots();
    let b = list
        .iter_mut()
        .find(|b| b.name == bot_name)
        .ok_or_else(|| format!("no bot {bot_name}"))?;
    b.connections.retain(|c| c.name != name);
    let (kind, command, url) = if plan.kind == "stdio" {
        (
            "stdio".to_string(),
            mcp_url
                .split_whitespace()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
            None,
        )
    } else {
        ("http".to_string(), vec![], Some(mcp_url.to_string()))
    };
    b.connections.push(Conn {
        name: name.to_string(),
        kind,
        command,
        url,
        token_env: None,
        auth: plan.auth.clone(),
        docs_url: if docs_url.is_empty() {
            None
        } else {
            Some(docs_url.to_string())
        },
        ..Default::default()
    });
    save("bots.json", &list)?;
    // Keep what we learned next to the bot, for the daemon and for later runs.
    let dir = home().join("sites");
    let _ = std::fs::create_dir_all(&dir);
    let note = format!("# {name}\nbot: {bot_name}\nmcp: {mcp_url}\ndocs: {docs_url}\nlogin: {}\nscopes: {}\n\n{}\n", plan.auth, plan.scopes, plan.report);
    let _ = std::fs::write(dir.join(format!("{bot_name}-{name}.md")), note);
    let next = match plan.auth.as_str() {
        _ if plan.kind == "stdio" => format!("Next: grok-connect-bot tools {bot_name}  (the app starts that command and holds it)"),
        "oauth" => format!("Next: grok-connect-bot login {bot_name} {name}  (sign in in the browser), then: grok-connect-bot tools {bot_name}"),
        "token" => format!("Next: set the token in an env var, then: grok-connect-bot login {bot_name} {name} --token-env THAT_VAR"),
        _ => format!("Next: grok-connect-bot tools {bot_name}"),
    };
    Ok(format!(
        "Saved the new site {name} for bot {bot_name}.\n{}\n{next}",
        plan.report
    ))
}
