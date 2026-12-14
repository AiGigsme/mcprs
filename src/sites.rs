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

/// Extract http(s) URLs from text, de-duplicated, in order of appearance.
pub fn extract_urls(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(pos) = rest.find("http") {
        let seg = &rest[pos..];
        let end = seg
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '[' | ']' | '}' | '|')
            })
            .unwrap_or(seg.len());
        let url = seg[..end]
            .trim_end_matches(['.', ',', ';', ':', ')', ']'])
            .to_string();
        if (url.starts_with("http://") || url.starts_with("https://")) && !out.contains(&url) {
            out.push(url);
        }
        rest = &seg[end.max(1)..];
        if out.len() >= 24 {
            break;
        }
    }
    out
}

fn mcp_url_score(url: &str) -> i32 {
    let low = url.to_lowercase();
    if low.contains("duckduckgo.com") {
        return -10;
    }
    let mut s = 0;
    if low.contains("mcp") {
        s += 2;
    }
    if low.contains("/mcp") {
        s += 3;
    }
    if low.ends_with("/mcp") || low.contains("/mcp?") || low.contains("/mcp/") {
        s += 2;
    }
    s
}

/// Best MCP-endpoint-looking URL (must actually mention `mcp`), if any.
pub fn pick_mcp_candidate(urls: &[String]) -> Option<String> {
    let mut best: Option<(i32, String)> = None;
    for u in urls {
        let s = mcp_url_score(u);
        if s > 0 && best.as_ref().map(|(bs, _)| s > *bs).unwrap_or(true) {
            best = Some((s, u.clone()));
        }
    }
    best.map(|(_, u)| u)
}

fn name_tokens(name: &str) -> Vec<String> {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
        .filter(|w| !matches!(*w, "mcp" | "server" | "the" | "www" | "com"))
        .map(|s| s.to_string())
        .collect()
}

fn mentions_name(text: &str, tokens: &[String]) -> bool {
    let low = text.to_lowercase();
    tokens.iter().any(|t| low.contains(t))
}

pub struct SiteResearch {
    pub report: String,
    /// Short verdict (first lines of the report) for the status bar.
    pub verdict: String,
    pub candidate_mcp: Option<String>,
    pub candidate_docs: Option<String>,
}

/// Research whether a named site/app offers MCP — the wizard's "Check"
/// step. Local notes (kb_search) + web search + the docs page (given, or
/// the top search hit) + one model pass over that evidence. Everything is
/// labelled UNVERIFIED: the candidate only becomes a connection after
/// `analyze_site` probes it and the user confirms.
pub fn research_site(site_name: &str, docs_url: &str) -> SiteResearch {
    let name = site_name.trim();
    // Verdict lines go FIRST in the report (rendered large by the GUI);
    // everything else is evidence, rendered collapsed.
    let mut lines: Vec<String> = Vec::new();
    let mut evidence_lines: Vec<String> = Vec::new();
    let mut pool: Vec<String> = Vec::new();
    let mut evidence = String::new();
    let tokens = name_tokens(name);

    // Search notes by the site's own name, then keep only passages that
    // actually mention it — a "name MCP server" query matches every MCP
    // passage in an MCP-heavy knowledge base and buries the verdict.
    let kb = cofi::kb_search(name, 5);
    let hits: Vec<&str> = kb
        .split("\n\n")
        .filter(|p| mentions_name(p, &tokens))
        .collect();
    if hits.is_empty() {
        evidence_lines.push(format!("Local notes: no passage mentions '{name}'."));
    } else {
        let joined = hits.iter().take(2).cloned().collect::<Vec<_>>().join("\n");
        evidence_lines.push(format!(
            "Local notes mentioning {name}:\n{}",
            joined.chars().take(600).collect::<String>()
        ));
        evidence.push_str(&joined);
    }

    let mut first_hit: Option<String> = None;
    match cofi::web_search(&format!("{name} MCP server model context protocol")) {
        Ok(text) => {
            // DuckDuckGo sometimes serves a bot-challenge page instead of
            // results; that page text is not evidence and must never be
            // shown as if it were search results.
            let blocked = text.contains("bots use DuckDuckGo")
                || text.contains("complete the following challenge");
            if blocked {
                evidence_lines.push(
                    "Web search: the search engine blocked the automated query (bot challenge) — counted as no results."
                        .into(),
                );
            } else if text.starts_with("No parsed results") {
                evidence_lines.push("Web search: no results.".into());
                pool.extend(
                    extract_urls(&text)
                        .into_iter()
                        .filter(|u| !u.contains("duckduckgo.com")),
                );
            } else {
                evidence_lines.push(format!(
                    "Web search:\n{}",
                    text.chars().take(900).collect::<String>()
                ));
                let urls: Vec<String> = extract_urls(&text)
                    .into_iter()
                    .filter(|u| !u.contains("duckduckgo.com"))
                    .collect();
                first_hit = urls.first().cloned();
                evidence.push_str(&text);
                pool.extend(urls);
            }
        }
        Err(e) => evidence_lines.push(format!(
            "Web search failed ({e}) — continuing with what we have."
        )),
    }

    let docs_to_read: Vec<String> = if !docs_url.trim().is_empty() {
        vec![docs_url.trim().to_string()]
    } else if let Some(u) = &first_hit {
        vec![u.clone()]
    } else {
        Vec::new()
    };
    for du in docs_to_read.iter().take(2) {
        match cofi::read_page(du) {
            Ok(text) => {
                evidence_lines.push(format!("Docs page read: {du}"));
                for h in doc_hints(&text) {
                    evidence_lines.push(format!("  - {h}"));
                }
                evidence.push_str(&text);
                pool.extend(
                    extract_urls(&text)
                        .into_iter()
                        .filter(|u| !u.contains("duckduckgo.com")),
                );
            }
            Err(e) => evidence_lines.push(format!("Docs page {du}: could not read ({e}).")),
        }
    }

    // One model pass over the evidence — suggestions stay UNVERIFIED and
    // still have to survive the probe in analyze_site.
    let excerpt: String = evidence.chars().take(6000).collect();
    if excerpt.contains("http") {
        let prompt = format!(
            "From the evidence below, list any MCP server endpoint URLs for \"{name}\" (https URLs that an MCP client would connect to). Reply JSON only: {{\"urls\": [\"...\"]}}. If none are stated, use an empty list — do not invent URLs.\nEvidence:\n{excerpt}"
        );
        if let Ok(raw) = crate::llm_ask(&prompt, "") {
            let model_urls = extract_urls(&raw);
            if !model_urls.is_empty() {
                evidence_lines.push(format!(
                    "Model suggestion (UNVERIFIED): {}",
                    model_urls.join(", ")
                ));
                pool.extend(model_urls);
            }
        }
    }

    let candidate_mcp = pick_mcp_candidate(&pool);
    let candidate_docs = if docs_url.trim().is_empty() {
        first_hit.filter(|u| Some(u) != candidate_mcp.as_ref())
    } else {
        Some(docs_url.trim().to_string())
    };
    match &candidate_mcp {
        Some(c) => lines.push(format!(
            "✅ {name} may have MCP — candidate url found (UNVERIFIED until probed): {c}\nNext: press 🔍 Analyze site — it probes that url and learns the login type. Nothing is saved yet."
        )),
        None => lines.push(format!(
            "❌ I couldn't find an MCP server for {name}. It may not offer MCP (yet) — many sites don't.\nPlease provide the MCP url: paste it into the MCP url field below (you'll find it on the site's docs/developer page), then press 🔍 Analyze site. If the site has no MCP url, MCPrs cannot connect to it as a tool server — you can still use ✅ Tasks drafts and cofi web_search / read_page / kb_search through 💬 Ask."
        )),
    }
    lines.insert(
        0,
        format!("Checked {name} for an MCP server (local notes + web + docs + model)."),
    );
    let verdict = lines.join(" ");
    let report = format!(
        "{}\nEvidence (details):\n{}",
        lines.join("\n"),
        evidence_lines.join("\n")
    );
    SiteResearch {
        report,
        verdict,
        candidate_mcp,
        candidate_docs,
    }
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
        lines.insert(
            0,
            "Verdict: local command server — no web login. Press Test to list its tools."
                .to_string(),
        );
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
    lines.insert(
        0,
        format!(
            "Verdict: {} — login: {} ({}).",
            if reachable {
                "the MCP endpoint answered the probe"
            } else {
                "the MCP endpoint did NOT answer"
            },
            auth,
            if guessed {
                "guessed — confirm before relying on it"
            } else {
                "learned from the probe/docs"
            }
        ),
    );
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

    #[test]
    fn extract_and_pick_mcp_urls() {
        let text = "docs at https://example.com/docs, endpoint https://api.example.com/mcp). \
                    again https://api.example.com/mcp) and http://x.test/mcp?key=1 end";
        let urls = extract_urls(text);
        assert_eq!(
            urls.len(),
            3,
            "deduped + trailing punctuation trimmed: {urls:?}"
        );
        assert!(urls.contains(&"https://api.example.com/mcp".to_string()));
        // Endpoint-shaped URL beats a docs page that merely mentions mcp.
        assert_eq!(
            pick_mcp_candidate(&[
                "https://example.com/mcp-server-docs".into(),
                "https://api.example.com/mcp".into(),
            ]),
            Some("https://api.example.com/mcp".into())
        );
        assert_eq!(
            pick_mcp_candidate(&["https://example.com/docs".into()]),
            None
        );
    }

    #[test]
    fn name_mention_filter_and_analyze_verdict_first() {
        let t = name_tokens("aigigs.me");
        assert_eq!(t, vec!["aigigs".to_string()]);
        assert!(mentions_name("Visit Aigigs today", &t));
        assert!(!mentions_name("cofi mcp server notes everywhere", &t));
        let p = analyze_site("npx -y some-server", "");
        assert!(p.report.starts_with("Verdict:"), "{}", p.report);
    }
}
