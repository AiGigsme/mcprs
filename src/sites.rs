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

#[derive(Debug, Clone, PartialEq)]
pub struct DocExtraction {
    pub auth: String,
    pub scopes: String,
    pub notes: String,
}

/// Ask the configured model to extract login facts from fetched docs.
/// The result is a *draft*: callers must label it unverified and let
/// the user confirm. Returns None on any failure/validation problem.
pub fn extract_from_docs(text: &str) -> Option<DocExtraction> {
    let excerpt: String = text.chars().take(6000).collect();
    let prompt = format!(
        "Read these MCP server docs and extract only what they state. Reply with JSON only, no prose:\n{{\"auth\": \"none|oauth|token\", \"scopes\": \"space-separated scopes or empty\", \"notes\": \"one sentence citing the evidence\"}}\nIf the docs do not say, use auth=\"none\" and empty scopes. Docs:\n{excerpt}"
    );
    let raw = crate::llm_ask(&prompt, "").ok()?;
    parse_extraction(&raw)
}

/// Parse + validate a model extraction reply. Pure (unit-tested).
pub fn parse_extraction(raw: &str) -> Option<DocExtraction> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    if end <= start {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&raw[start..=end]).ok()?;
    let auth = v
        .get("auth")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if !matches!(auth.as_str(), "none" | "oauth" | "token") {
        return None;
    }
    let scopes_raw = v.get("scopes").and_then(|x| x.as_str()).unwrap_or("");
    let scopes: String = scopes_raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | ':' | '.' | '/'))
        .take(160)
        .collect::<String>()
        .trim()
        .to_string();
    let notes: String = v
        .get("notes")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .chars()
        .take(240)
        .collect();
    Some(DocExtraction {
        auth,
        scopes,
        notes,
    })
}

pub struct SitePlan {
    pub auth: String,
    pub scopes: String,
    pub report: String,
    pub kind: String,
    /// The MCP endpoint actually answered (any HTTP status). False only
    /// on transport failure — saving then is almost certainly junk.
    pub reachable: bool,
    /// Auth type was guessed (fallback), not learned from the server/docs.
    pub guessed: bool,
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
                if let Some(ex) = extract_from_docs(&text) {
                    lines.push(format!(
                        "Model extraction (UNVERIFIED — confirm before relying on it): auth={} scopes={} notes={}",
                        ex.auth, ex.scopes, ex.notes
                    ));
                }
            }
        }
        lines.push("Login type chosen: none (stdio)".to_string());
        return SitePlan {
            auth: "none".into(),
            scopes: String::new(),
            report: lines.join("\n"),
            kind: "stdio".into(),
            reachable: true,
            guessed: false,
        };
    }
    let mut lines: Vec<String> = Vec::new();
    let mut docs_text: Option<String> = None;
    lines.push(format!("MCP url: {mcp_url}"));
    if !docs_url.is_empty() {
        lines.push(format!("Docs url: {docs_url}"));
        match cofi::read_page(docs_url) {
            Ok(text) => {
                docs_text = Some(text.clone());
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
    let (auth, scopes, conclusive, reachable, guessed) = match probe {
        Ok(r) => {
            lines.push(format!(
                "Probe: the server answered {} with no login, so no login is needed.",
                r.status()
            ));
            ("none".to_string(), String::new(), true, true, false)
        }
        Err(ureq::Error::Status(401, r)) => {
            let www = r.header("WWW-Authenticate").unwrap_or("").to_string();
            if www.contains("resource_metadata") {
                lines.push("Probe: it asks for OAuth sign-in (401 with login metadata).".into());
                match oauth::discover(mcp_url) {
                    Ok((_, _, _, scopes)) => {
                        lines.push(format!("Login scopes it wants: {scopes}"));
                        ("oauth".to_string(), scopes, true, true, false)
                    }
                    Err(e) => {
                        lines.push(format!("Login discovery did not finish: {e}. I will save it as OAuth and let login work it out."));
                        ("oauth".to_string(), String::new(), true, true, false)
                    }
                }
            } else {
                lines.push(
                    "Probe: it asks for a token (401). Save a token source with login --token-env."
                        .into(),
                );
                ("token".to_string(), String::new(), true, true, false)
            }
        }
        Err(ureq::Error::Status(code, _)) => {
            lines.push(format!("Probe: it answered {code} with no login. I will save it as OAuth and let login or tools confirm."));
            ("oauth".to_string(), String::new(), false, true, true)
        }
        Err(e) => {
            lines.push(format!("Probe: could not reach it from here ({e}). Nothing will be saved unless you confirm saving anyway."));
            ("oauth".to_string(), String::new(), false, false, true)
        }
    };
    let (mut auth, mut scopes) = (auth, scopes);
    if let Some(text) = &docs_text {
        if let Some(ex) = extract_from_docs(text) {
            lines.push(format!(
                "Model extraction (UNVERIFIED — confirm before saving): auth={} scopes={} notes={}",
                ex.auth, ex.scopes, ex.notes
            ));
            if !conclusive {
                auth = ex.auth.clone();
                if scopes.is_empty() {
                    scopes = ex.scopes.clone();
                }
                lines.push("Probe was inconclusive, so the login type below comes from the docs draft above, not the probe.".into());
            }
        }
    }
    lines.push(format!("Login type chosen: {auth}"));
    SitePlan {
        auth,
        scopes,
        report: lines.join("\n"),
        kind: "http".into(),
        reachable,
        guessed,
    }
}

pub fn save_site(
    bot_name: &str,
    name: &str,
    mcp_url: &str,
    docs_url: &str,
    plan: &SitePlan,
) -> Result<String, String> {
    save_site_confirmed(bot_name, name, mcp_url, docs_url, plan, false)
}

/// Save a site plan. When `allow_unreachable` is false (CLI default),
/// a plan whose endpoint never answered is refused — saving guesses
/// creates permanent junk connections. The GUI's explicit
/// "Save anyway" click and CLI `--save-anyway` pass true.
pub fn save_site_confirmed(
    bot_name: &str,
    name: &str,
    mcp_url: &str,
    docs_url: &str,
    plan: &SitePlan,
    allow_unreachable: bool,
) -> Result<String, String> {
    if !plan.reachable && !allow_unreachable {
        return Err(format!(
            "Not saved: {mcp_url} could not be reached, so its login type would be a guess. Fix the URL/network and retry, or confirm saving anyway (CLI: connect build ... --save-anyway; GUI: Save anyway button)."
        ));
    }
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
        _ if plan.kind == "stdio" => format!("Next: mcprs tools {bot_name}  (the app starts that command and holds it)"),
        "oauth" => format!("Next: mcprs login {bot_name} {name}  (sign in in the browser), then: mcprs tools {bot_name}"),
        "token" => format!("Next: set the token in an env var, then: mcprs login {bot_name} {name} --token-env THAT_VAR"),
        _ => format!("Next: mcprs tools {bot_name}"),
    };
    Ok(format!(
        "Saved the new site {name} for bot {bot_name}.\n{}\n{next}",
        plan.report
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extraction_parses_and_validates() {
        let ok = parse_extraction(
            "here: {\"auth\": \"oauth\", \"scopes\": \"api:v0 offline_access\", \"notes\": \"docs say sign in with OAuth\"} done",
        )
        .unwrap();
        assert_eq!(ok.auth, "oauth");
        assert_eq!(ok.scopes, "api:v0 offline_access");
        // Invalid auth values and scopes with junk are rejected/sanitized.
        assert!(parse_extraction("{\"auth\": \"magic\"}").is_none());
        let dirty = parse_extraction(
            "{\"auth\": \"token\", \"scopes\": \"a;b\\\"drop\", \"notes\": \"x\"}",
        )
        .unwrap();
        assert_eq!(dirty.auth, "token");
        assert!(!dirty.scopes.contains(';'));
        assert!(parse_extraction("no json").is_none());
    }
}
