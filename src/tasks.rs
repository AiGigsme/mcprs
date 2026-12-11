//! Todo & Task bot: simple deliverables a bot drafts for you — an email,
//! a report, research notes, a doc/deck/sheet — from your instructions,
//! optionally informed by web search + your knowledge base. The result
//! is formatted markdown in a copy-paste pane; sending/sharing uses the
//! OS handoff (copy, save, print, mailto:) — no platform OAuth maze.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::{docs, engine, home, llm_ask, load, save};
use grok_shared as cofi;

pub const KINDS: &[&str] = &["note", "email", "report", "info", "doc", "slides", "sheet"];

#[derive(Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub bot: String,
    pub title: String,
    /// note | email | report | info | doc | slides | sheet
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub research: bool,
    /// todo | doing | done | failed
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub due: String,
}

impl Default for Task {
    fn default() -> Self {
        Self {
            id: String::new(),
            bot: String::new(),
            title: String::new(),
            kind: "note".into(),
            instructions: String::new(),
            research: false,
            status: "todo".into(),
            result: String::new(),
            sources: vec![],
            created_at: String::new(),
            updated_at: String::new(),
            due: String::new(),
        }
    }
}

pub fn load_tasks() -> Vec<Task> {
    load("tasks.json")
}

pub fn save_tasks(tasks: &[Task]) -> Result<(), String> {
    save("tasks.json", &tasks)
}

pub fn tasks_for(bot: &str) -> Vec<Task> {
    load_tasks().into_iter().filter(|t| t.bot == bot).collect()
}

fn stamp() -> String {
    engine::iso(&engine::now_local())
}

pub fn create_task(
    bot: &str,
    title: &str,
    kind: &str,
    instructions: &str,
    research: bool,
    due: &str,
) -> Result<Task, String> {
    let kind = if KINDS.contains(&kind) { kind } else { "note" };
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let task = Task {
        id: format!("{}-{secs}", docs::slugify(title)),
        bot: bot.to_string(),
        title: title.to_string(),
        kind: kind.to_string(),
        instructions: instructions.to_string(),
        research,
        status: "todo".into(),
        result: String::new(),
        sources: vec![],
        created_at: stamp(),
        updated_at: stamp(),
        due: due.to_string(),
    };
    let mut all = load_tasks();
    all.push(task.clone());
    save_tasks(&all)?;
    Ok(task)
}

pub fn upsert_task(task: &Task) -> Result<(), String> {
    let mut all = load_tasks();
    if let Some(existing) = all.iter_mut().find(|t| t.id == task.id) {
        *existing = task.clone();
    } else {
        all.push(task.clone());
    }
    save_tasks(&all)
}

pub fn delete_task(id: &str) -> Result<(), String> {
    let mut all = load_tasks();
    all.retain(|t| t.id != id);
    save_tasks(&all)
}

pub fn extract_urls(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for token in text
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | ','))
    {
        let t = token.trim_end_matches(['.', ';', ':']);
        if (t.starts_with("http://") || t.starts_with("https://")) && !out.iter().any(|u| u == t) {
            out.push(t.to_string());
        }
        if out.len() >= 3 {
            break;
        }
    }
    out
}

/// Gather context for a task: local notes always (cheap), web pages
/// only when research is on. Returns (context text, source labels).
pub fn gather_context(task: &Task) -> (String, Vec<String>) {
    let mut parts: Vec<String> = Vec::new();
    let mut sources: Vec<String> = Vec::new();
    let query = format!("{} {}", task.title, task.instructions);
    // Research off means a pure draft from instructions: injecting KB
    // hits uninvited derails small local models (verified live — a
    // tinyllama email draft wandered into unrelated notes content).
    if task.research {
        let kb = cofi::kb_search(&query, 3);
        if !kb.starts_with("No ") && !kb.is_empty() {
            parts.push(format!(
                "[local notes]\n{}",
                kb.chars().take(3000).collect::<String>()
            ));
            sources.push("local knowledge base".into());
        }
        if let Ok(results) = cofi::web_search(&query) {
            let urls = extract_urls(&results);
            parts.push(format!(
                "[web search results]\n{}",
                results.chars().take(2500).collect::<String>()
            ));
            for u in urls.iter().take(2) {
                sources.push(u.clone());
                if let Ok(page) = cofi::read_page(u) {
                    parts.push(format!(
                        "[page {u}]\n{}",
                        page.chars().take(4000).collect::<String>()
                    ));
                }
            }
        }
    }
    (parts.join("\n\n"), sources)
}

pub fn build_prompt(task: &Task, context: &str) -> String {
    let kind_guidance = match task.kind.as_str() {
        "email" => "Write a ready-to-send email in markdown: a 'Subject:' line first, then the body. Friendly, concise, plain formatting. No placeholders like [Your Name] unless the instructions imply them.",
        "slides" => "Write slide content in markdown ONLY: each slide starts with a '## Slide title' heading followed by short bullet lines. No preamble or commentary outside the slides.",
        "sheet" => "Write ONLY a markdown table (pipe-separated rows, header row first, then a |---| separator row). Numbers as plain numbers. No commentary outside the table.",
        "report" => "Write a structured report in markdown with ## section headings, short paragraphs, and bullet lists where they help. End with a '## Sources' section listing only sources actually provided.",
        "info" => "Write a clear briefing in markdown with headings and bullets. Separate facts from suggestions. Cite provided sources inline by name/URL.",
        "doc" => "Write a clean document in markdown with a # title, ## headings, paragraphs and bullets.",
        _ => "Write the piece in markdown with headings and bullets where useful. Keep it focused and ready to copy-paste.",
    };
    let mut prompt = format!(
        "You are drafting a {kind} for a bot user. Title: {title}\nInstructions: {instructions}\n\n{kind_guidance}\n\nRules: use only the context below for facts; if the context lacks something, say what is missing instead of inventing it. Output only the draft itself, in markdown, no preamble like 'Here is...'.\n",
        kind = task.kind,
        title = task.title,
        instructions = task.instructions,
    );
    if !context.trim().is_empty() {
        prompt.push_str(&format!("\nContext:\n{context}\n"));
    }
    prompt
}

fn strip_code_fence(s: &str) -> String {
    let t = s.trim();
    if let Some(rest) = t.strip_prefix("```") {
        let rest = rest.strip_prefix("markdown").unwrap_or(rest);
        if let Some(end) = rest.rfind("```") {
            return rest[..end].trim().to_string();
        }
    }
    t.to_string()
}

/// Draft a task with the configured provider. Persists result+status.
pub fn execute_task(task_id: &str) -> Result<Task, String> {
    let mut all = load_tasks();
    let idx = all
        .iter()
        .position(|t| t.id == task_id)
        .ok_or_else(|| format!("no task {task_id}"))?;
    all[idx].status = "doing".into();
    let _ = save_tasks(&all);
    let mut task = all[idx].clone();
    let (context, sources) = gather_context(&task);
    let prompt = build_prompt(&task, &context);
    match llm_ask(&prompt, "") {
        Ok(raw) => {
            task.result = strip_code_fence(&raw);
            task.sources = sources;
            task.status = "done".into();
        }
        Err(e) => {
            task.status = "failed".into();
            task.result = format!("Drafting failed: {e}");
        }
    }
    task.updated_at = stamp();
    upsert_task(&task)?;
    Ok(task)
}

pub fn task_dir() -> PathBuf {
    home().join("tasks")
}

/// Export a task result in a format. Returns the written path.
pub fn export_task(task: &Task, format: &str) -> Result<PathBuf, String> {
    export_task_in(task, format, &task_dir())
}

pub fn export_task_in(task: &Task, format: &str, dir: &std::path::Path) -> Result<PathBuf, String> {
    if task.result.trim().is_empty() {
        return Err("task has no result yet — draft it first".into());
    }
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{e}"))?;
    let base = docs::slugify(&task.title);
    let (path, bytes): (PathBuf, Vec<u8>) = match format {
        "md" => (
            dir.join(format!("{base}.md")),
            task.result.as_bytes().to_vec(),
        ),
        "html" => (
            dir.join(format!("{base}.html")),
            docs::markdown_to_html(&task.title, &task.result).into_bytes(),
        ),
        "docx" => (
            dir.join(format!("{base}.docx")),
            docs::write_docx(&task.title, &task.result),
        ),
        "pptx" => {
            let slides = markdown_slides(&task.result);
            (dir.join(format!("{base}.pptx")), docs::write_pptx(&slides))
        }
        "xlsx" => {
            let rows = docs::markdown_table_rows(&task.result);
            let (headers, data) = if rows.is_empty() {
                (
                    vec!["Note".to_string()],
                    vec![vec![task.result.chars().take(200).collect::<String>()]],
                )
            } else {
                (rows[0].clone(), rows[1..].to_vec())
            };
            (
                dir.join(format!("{base}.xlsx")),
                docs::write_xlsx(&headers, &data, &task.title),
            )
        }
        "csv" => {
            let rows = docs::markdown_table_rows(&task.result);
            let text = if rows.is_empty() {
                task.result.clone()
            } else {
                rows.iter()
                    .map(|r| {
                        r.iter()
                            .map(|c| {
                                if c.contains(',') || c.contains('"') {
                                    format!("\"{}\"", c.replace('"', "\"\""))
                                } else {
                                    c.clone()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            (dir.join(format!("{base}.csv")), text.into_bytes())
        }
        other => {
            return Err(format!(
                "unknown format {other} (md|html|docx|pptx|xlsx|csv)"
            ))
        }
    };
    std::fs::write(&path, &bytes).map_err(|e| format!("{e}"))?;
    Ok(path)
}

/// Split markdown into (title, body) slides at ## headings (or #).
pub fn markdown_slides(md: &str) -> Vec<(String, String)> {
    let mut slides: Vec<(String, String)> = Vec::new();
    let mut title = String::new();
    let mut body = String::new();
    let flush = |title: &mut String, body: &mut String, slides: &mut Vec<(String, String)>| {
        if !title.trim().is_empty() || !body.trim().is_empty() {
            slides.push((
                if title.trim().is_empty() {
                    "Slide".into()
                } else {
                    title.trim().to_string()
                },
                body.trim().to_string(),
            ));
        }
        title.clear();
        body.clear();
    };
    for line in md.lines() {
        let t = line.trim_start();
        if (t.starts_with("## ") || t.starts_with("# ")) && !t.starts_with("###") {
            flush(&mut title, &mut body, &mut slides);
            title = t.trim_start_matches('#').trim().to_string();
        } else {
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(line);
        }
    }
    flush(&mut title, &mut body, &mut slides);
    if slides.is_empty() {
        slides.push(("Result".into(), md.trim().to_string()));
    }
    slides
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_shapes_by_kind() {
        let mut t = Task::default();
        t.title = "Ship it".into();
        t.kind = "email".into();
        t.instructions = "Tell Ana the build is ready".into();
        let p = build_prompt(&t, "");
        assert!(
            p.contains("Subject:") && p.contains("ready-to-send email"),
            "{p}"
        );
        t.kind = "sheet".into();
        assert!(build_prompt(&t, "").contains("markdown table"));
        t.kind = "slides".into();
        assert!(build_prompt(&t, "").contains("## Slide title"));
    }

    #[test]
    fn slides_split_on_headings() {
        let slides = markdown_slides("# Deck\n\nintro\n\n## Middle\n\n- a\n- b\n\n## End\n\nbye");
        assert_eq!(slides.len(), 3);
        assert_eq!(slides[1].0, "Middle");
        assert!(slides[1].1.contains("- a"));
    }

    #[test]
    fn urls_extracted_and_deduped() {
        let urls = extract_urls(
            "see https://example.com/a. and https://example.com/a, plus http://x.io/p",
        );
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[0], "https://example.com/a");
    }

    #[test]
    fn exports_have_right_magic() {
        let mut t = Task::default();
        t.title = "Quarterly Notes".into();
        t.result = "# Notes\n\n| Item | Qty |\n|---|---|\n| Widget | 3 |\n".into();
        let dir =
            std::env::temp_dir().join(format!("mcprs-task-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let docx = export_task_in(&t, "docx", &dir).unwrap();
        let bytes = std::fs::read(&docx).unwrap();
        assert_eq!(&bytes[..2], b"PK");
        let xlsx = export_task_in(&t, "xlsx", &dir).unwrap();
        let bytes = std::fs::read(&xlsx).unwrap();
        assert_eq!(&bytes[..2], b"PK");
        assert!(String::from_utf8_lossy(&bytes).contains("Widget"));
        let html = export_task_in(&t, "html", &dir).unwrap();
        assert!(std::fs::read_to_string(&html).unwrap().contains("<table>"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
