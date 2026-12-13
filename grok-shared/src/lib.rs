//! Cofi tools in Rust: web_search, read_page, kb_search, kb_list, ask_llm.
//! No Python needed. Used as the built-in "cofi" connection.
//! Also hosts `provider` (Ollama catalog/chat + OpenAI-compatible chat)
//! shared by grok-cursor-bot and grok-connect-bot.
pub mod provider;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub fn kb_dir() -> PathBuf {
    if let Ok(d) = std::env::var("GROK_KB_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    for var in ["HOME", "USERPROFILE"] {
        if let Ok(home) = std::env::var(var) {
            if home.is_empty() {
                continue;
            }
            let p = PathBuf::from(&home).join("tools/knowledge");
            if p.exists() {
                return p;
            }
        }
    }
    // State-home fallback: a fresh/Windows rig with no ~/tools can seed
    // $GROK_CONNECT_HOME/knowledge instead of relying on the cwd.
    if let Ok(gh) = std::env::var("GROK_CONNECT_HOME") {
        if !gh.is_empty() {
            let p = PathBuf::from(&gh).join("knowledge");
            if p.exists() {
                return p;
            }
        }
    }
    PathBuf::from("knowledge")
}

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

pub fn strip_html(html: &str) -> String {
    let lower = html.to_lowercase();
    let mut text = html.to_string();
    for tag in ["script", "style", "noscript"] {
        while let Some(start) = text.to_lowercase().find(&format!("<{tag}")) {
            let Some(end_rel) = text[start..].to_lowercase().find(&format!("</{tag}>")) else {
                break;
            };
            text.replace_range(start..start + end_rel + tag.len() + 3, " ");
        }
    }
    let _ = lower;
    let mut out = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push('\n');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = decode_entities(&out);
    out.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn web_search(query: &str) -> Result<String, String> {
    let url = format!("https://html.duckduckgo.com/html/?q={}", url_encode(query));
    let html = ureq::get(&url)
        .set("User-Agent", "grok-bot/0.1")
        .call()
        .map_err(|e| format!("search failed: {e}"))?
        .into_string()
        .map_err(|e| format!("{e}"))?;
    let mut results: Vec<(String, String)> = Vec::new();
    let mut rest = html.as_str();
    while let Some(pos) = rest.find("result__a") {
        let seg = &rest[pos..];
        let Some(href_start) = seg.find("href=\"") else {
            break;
        };
        let seg2 = &seg[href_start + 6..];
        let Some(href_end) = seg2.find('"') else {
            break;
        };
        let href = decode_entities(&seg2[..href_end]).replace("//duckduckgo.com/l/?uddg=", "");
        let href = href.split('&').next().unwrap_or(&href).to_string();
        let Some(gt) = seg2.find('>') else { break };
        let seg3 = &seg2[gt + 1..];
        let Some(lt) = seg3.find('<') else { break };
        let title = decode_entities(seg3[..lt].trim());
        if !title.is_empty() {
            results.push((title, href));
        }
        if results.len() >= 8 {
            break;
        }
        rest = &seg[href_start + 6..];
    }
    if results.is_empty() {
        // Fall back to readable text so the caller still gets something useful.
        let text = strip_html(&html);
        return Ok(format!(
            "No parsed results. Page text:\n{}",
            text.chars().take(2000).collect::<String>()
        ));
    }
    let mut out = format!("Search results for \"{query}\":\n");
    for (i, (t, u)) in results.iter().enumerate() {
        out.push_str(&format!("{}. {}\n   {}\n", i + 1, t, u));
    }
    Ok(out)
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn read_page(url: &str) -> Result<String, String> {
    let body = ureq::get(url)
        .set("User-Agent", "grok-bot/0.1")
        .call()
        .map_err(|e| format!("fetch failed: {e}"))?
        .into_string()
        .map_err(|e| format!("{e}"))?;
    let text = strip_html(&body);
    Ok(format!(
        "PAGE: {url}\n{}",
        text.chars().take(8000).collect::<String>()
    ))
}

fn kb_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if matches!(
                p.extension().and_then(|x| x.to_str()),
                Some("md") | Some("txt")
            ) {
                out.push(p);
            }
        }
    }
    walk(dir, &mut out);
    out.sort();
    out
}

fn tokenize(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2)
        .map(|w| w.to_string())
        .collect()
}

pub fn kb_search(query: &str, k: usize) -> String {
    let dir = kb_dir();
    let files = kb_files(&dir);
    if files.is_empty() {
        return format!(
            "No documents found in {}. Add .txt or .md files there.",
            dir.display()
        );
    }
    let q = tokenize(query);
    let mut qf: HashMap<String, usize> = HashMap::new();
    for w in &q {
        *qf.entry(w.clone()).or_default() += 1;
    }
    let mut scored: Vec<(f64, String, String)> = Vec::new();
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        for chunk in text.split("\n\n") {
            let chunk = chunk.trim();
            if chunk.len() < 40 {
                continue;
            }
            let words = tokenize(chunk);
            let mut score = 0f64;
            for w in &words {
                if let Some(c) = qf.get(w) {
                    score += *c as f64;
                }
            }
            if score > 0.0 {
                scored.push((
                    score / (words.len() as f64 + 10.0),
                    f.display().to_string(),
                    chunk.chars().take(900).collect(),
                ));
            }
        }
    }
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(k.max(1));
    if scored.is_empty() {
        return format!("No relevant passage found for: {query}");
    }
    scored
        .iter()
        .map(|(_, file, text)| format!("[from {file}]\n{text}"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn kb_list() -> String {
    let dir = kb_dir();
    let files = kb_files(&dir);
    if files.is_empty() {
        return format!(
            "knowledge base is empty or missing ({}). Set GROK_KB_DIR to your knowledge folder (e.g. ~/tools/knowledge), or seed {} with .md files.",
            dir.display(),
            dir.display()
        );
    }
    let mut out = format!("Files in {}:\n", dir.display());
    for f in files {
        out.push_str(&format!("- {}\n", f.display()));
    }
    out
}

pub fn ask_llm(prompt: &str, model: &str) -> Result<String, String> {
    let cfg = provider::ProviderConfig {
        model: model.to_string(),
        ..Default::default()
    };
    provider::chat(&cfg, "", prompt)
}

/// Names and JSON schemas of the built-in cofi tools, in MCP tools/list shape.
pub fn tool_defs() -> serde_json::Value {
    serde_json::json!([
        {"name":"web_search","description":"Search the web via DuckDuckGo. Returns titles and URLs.","inputSchema":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}},
        {"name":"read_page","description":"Fetch a URL and return readable text.","inputSchema":{"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}},
        {"name":"kb_search","description":"Search the local knowledge base (.md/.txt).","inputSchema":{"type":"object","properties":{"query":{"type":"string"},"k":{"type":"number"}},"required":["query"]}},
        {"name":"kb_list","description":"List the local knowledge base files.","inputSchema":{"type":"object","properties":{}}},
        {"name":"ask_llm","description":"Ask the local Ollama model.","inputSchema":{"type":"object","properties":{"prompt":{"type":"string"},"model":{"type":"string"}},"required":["prompt"]}}
    ])
}

pub fn call_tool(name: &str, args: &serde_json::Value) -> Result<String, String> {
    match name {
        "web_search" => web_search(args.get("query").and_then(|v| v.as_str()).unwrap_or("")),
        "read_page" => read_page(args.get("url").and_then(|v| v.as_str()).unwrap_or("")),
        "kb_search" => Ok(kb_search(
            args.get("query").and_then(|v| v.as_str()).unwrap_or(""),
            args.get("k").and_then(|v| v.as_u64()).unwrap_or(3) as usize,
        )),
        "kb_list" => Ok(kb_list()),
        "ask_llm" => ask_llm(
            args.get("prompt").and_then(|v| v.as_str()).unwrap_or(""),
            args.get("model")
                .and_then(|v| v.as_str())
                .unwrap_or("llama3.2"),
        ),
        _ => Err(format!("unknown cofi tool: {name}")),
    }
}
