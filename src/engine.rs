//! Routine engine v2: template rendering, LLM + tool steps, scheduling,
//! approval-aware execution, and run records. See docs/BLUEPRINT.md §4–§7.
//!
//! A routine step is either a tool call (closed over a connection) or an
//! LLM template. Step outputs are addressable by later steps:
//! `{{steps.<id>.output}}`, `{{steps.<id>.output.json.<path>}}`, plus
//! `{{bot.name}}`, `{{bot.display_name}}`, `{{bot.daily_focus}}`,
//! `{{bot.topic}}` (rotating topics), `{{inputs.<key>}}`,
//! `{{run.date}}`, `{{run.index}}`. No code execution, by design.

use chrono::{DateTime, Datelike, Local, NaiveTime, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;

use crate::{approve_routine, bot_color_hex, call_tool, mcp, routine_approved, Bot, Routine};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct StepResult {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub ok: bool,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub error: String,
    /// Rendered prompt/arguments actually used (for review/histories).
    #[serde(default)]
    pub rendered: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RunRecord {
    pub run_id: String,
    pub routine: String,
    pub bot: String,
    pub bot_color: String,
    pub started_at: String,
    pub finished_at: String,
    pub status: String, // success | failed | dry-run
    pub dry_run: bool,
    #[serde(default)]
    pub steps: Vec<StepResult>,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub model: String,
}

pub fn now_local() -> DateTime<Local> {
    Local::now()
}

pub fn iso(dt: &DateTime<Local>) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S%z").to_string()
}

/// Today's rotating topic: topics[day_of_year % len] — stable within a
/// day, advances daily, never repeats two days running (when len > 1).
pub fn rotating_topic(topics: &[String], day_of_year: u32) -> String {
    if topics.is_empty() {
        String::new()
    } else {
        topics[(day_of_year as usize) % topics.len()].clone()
    }
}

pub struct TemplateCtx {
    pub bot: Bot,
    pub inputs: serde_json::Value,
    pub outputs: HashMap<String, String>,
    pub run_date: String,
    pub run_index: u64,
    pub topic: String,
}

impl TemplateCtx {
    pub fn lookup(&self, key: &str) -> String {
        let key = key.trim();
        match key {
            "bot.name" => self.bot.name.clone(),
            "bot.display_name" => self.bot.title(),
            "bot.daily_focus" => self.bot.daily_focus.clone(),
            "bot.today" => self.run_date.clone(),
            "bot.topic" | "inputs.topic" => {
                if key == "inputs.topic" {
                    if let Some(v) = self.inputs.get("topic").and_then(|v| v.as_str()) {
                        return v.to_string();
                    }
                }
                self.topic.clone()
            }
            "run.date" => self.run_date.clone(),
            "run.index" => self.run_index.to_string(),
            _ if key.starts_with("inputs.") => self
                .inputs
                .pointer(&format!(
                    "/{}",
                    key.trim_start_matches("inputs.").replace('.', "/")
                ))
                .map(value_to_text)
                .unwrap_or_default(),
            _ if key.starts_with("steps.") => {
                let rest = &key["steps.".len()..];
                let parts: Vec<&str> = rest.split('.').collect();
                let Some(id) = parts.first() else {
                    return String::new();
                };
                let text = self.outputs.get(*id).cloned().unwrap_or_default();
                if parts.get(1) == Some(&"output") {
                    if parts.get(2) == Some(&"json") && parts.len() > 3 {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                            let path = parts[3..].join("/");
                            return v
                                .pointer(&format!("/{path}"))
                                .map(value_to_text)
                                .unwrap_or_default();
                        }
                    }
                    return text;
                }
                text
            }
            _ => String::new(),
        }
    }
}

pub fn value_to_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Render `{{key}}` placeholders. Unknown keys render empty (visible in
/// dry-run), never panic.
pub fn render(text: &str, ctx: &TemplateCtx) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        match (rest.find("{{"), rest.find("}}")) {
            (Some(a), Some(b)) if b > a => {
                out.push_str(&rest[..a]);
                out.push_str(&ctx.lookup(&rest[a + 2..b]));
                rest = &rest[b + 2..];
            }
            _ => {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

pub fn render_value(v: &serde_json::Value, ctx: &TemplateCtx) -> serde_json::Value {
    match v {
        serde_json::Value::String(s) => serde_json::Value::String(render(s, ctx)),
        serde_json::Value::Array(a) => {
            serde_json::Value::Array(a.iter().map(|x| render_value(x, ctx)).collect())
        }
        serde_json::Value::Object(o) => serde_json::Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), render_value(x, ctx)))
                .collect(),
        ),
        other => other.clone(),
    }
}

// ---------------- scheduling ----------------

fn parse_hm(at: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(at.trim(), "%H:%M").ok()
}

/// Effective schedule in minutes for interval-style routines.
pub fn effective_every_mins(r: &Routine) -> Option<u64> {
    if let Some(s) = &r.schedule {
        if s.kind == "interval" {
            return s.every_mins.or(r.every_mins);
        }
    }
    r.every_mins
}

/// Legacy due check kept for interval routines.
pub fn interval_due(r: &Routine, last_epoch: u64, now_epoch: u64) -> bool {
    match effective_every_mins(r) {
        None => true,
        Some(0) => true,
        Some(m) => now_epoch.saturating_sub(last_epoch) >= m * 60,
    }
}

/// Next run strictly after `from`, if the schedule determines one.
pub fn next_run(
    r: &Routine,
    last: Option<DateTime<Local>>,
    from: DateTime<Local>,
) -> Option<DateTime<Local>> {
    if let Some(s) = &r.schedule {
        match s.kind.as_str() {
            "interval" => {
                let mins = s.every_mins.or(r.every_mins).unwrap_or(0);
                if mins == 0 {
                    return Some(from);
                }
                let base = last.unwrap_or(from);
                let mut cand = base + chrono::Duration::minutes(mins as i64);
                if cand <= from {
                    cand = from + chrono::Duration::minutes(mins as i64);
                }
                return Some(cand);
            }
            "daily" => {
                let at = parse_hm(&s.at)?;
                let mut cand = from.date_naive().and_time(at);
                if cand <= from.naive_local() {
                    cand = (from.date_naive() + chrono::Days::new(1)).and_time(at);
                }
                return Local.from_local_datetime(&cand).single();
            }
            "weekly" => {
                let at = parse_hm(&s.at)?;
                for offset in 0..8u64 {
                    let day = from.date_naive() + chrono::Days::new(offset);
                    // chrono Weekday: Mon=0..Sun=6 to match our 0=Mon scheme.
                    let wd = day.weekday().num_days_from_monday() as u64;
                    if s.weekdays.contains(&wd) || s.weekdays.is_empty() {
                        let cand = day.and_time(at);
                        if cand > from.naive_local() {
                            return Local.from_local_datetime(&cand).single();
                        }
                    }
                }
                return None;
            }
            "cron" => return next_cron(&s.expr, from),
            _ => {}
        }
    }
    match effective_every_mins(r) {
        Some(m) if m > 0 => {
            let base = last.unwrap_or(from);
            Some(base + chrono::Duration::minutes(m as i64))
        }
        _ => Some(from),
    }
}

use chrono::TimeZone;

/// Latest scheduled occurrence at or before `now` for daily/weekly/cron.
fn latest_occurrence(r: &Routine, now: DateTime<Local>) -> Option<DateTime<Local>> {
    let s = r.schedule.as_ref()?;
    match s.kind.as_str() {
        "daily" => {
            let at = parse_hm(&s.at)?;
            let today = now.date_naive().and_time(at);
            let cand = if today <= now.naive_local() {
                today
            } else {
                (now.date_naive() - chrono::Days::new(1)).and_time(at)
            };
            Local.from_local_datetime(&cand).single()
        }
        "weekly" => {
            let at = parse_hm(&s.at)?;
            for back in 0..8u64 {
                let day = now.date_naive() - chrono::Days::new(back);
                let wd = day.weekday().num_days_from_monday() as u64;
                if s.weekdays.contains(&wd) || s.weekdays.is_empty() {
                    let cand = day.and_time(at);
                    if cand <= now.naive_local() {
                        return Local.from_local_datetime(&cand).single();
                    }
                }
            }
            None
        }
        "cron" => prev_cron(&s.expr, now),
        _ => None,
    }
}

/// All occurrences of a routine in [from, to), by stepping next_run.
/// Capped at 400 iterations (interval routines can be dense).
pub fn routine_occurrences(
    r: &Routine,
    last: Option<DateTime<Local>>,
    from: DateTime<Local>,
    to: DateTime<Local>,
) -> Vec<DateTime<Local>> {
    let mut out = Vec::new();
    let mut cursor = from - chrono::Duration::seconds(1);
    let mut cur_last = last;
    for _ in 0..400 {
        let Some(n) = next_run(r, cur_last, cursor) else {
            break;
        };
        if n >= to {
            break;
        }
        if n >= from {
            out.push(n);
        }
        cur_last = Some(n);
        cursor = n;
    }
    out
}

pub fn is_due(r: &Routine, last: Option<DateTime<Local>>, now: DateTime<Local>) -> bool {
    if !r.enabled {
        return false;
    }
    let Some(s) = &r.schedule else {
        let last_epoch = last.map(|d| d.timestamp().max(0) as u64).unwrap_or(0);
        return interval_due(r, last_epoch, now.timestamp().max(0) as u64);
    };
    if s.kind == "interval" || s.kind.is_empty() {
        let last_epoch = last.map(|d| d.timestamp().max(0) as u64).unwrap_or(0);
        return interval_due(r, last_epoch, now.timestamp().max(0) as u64);
    }
    let Some(occ) = latest_occurrence(r, now) else {
        return false;
    };
    if s.misfire == "skip" && now.signed_duration_since(occ) > chrono::Duration::hours(2) {
        return false;
    }
    match last {
        // Never run: due only for an occurrence that is today. A routine
        // created at 08:00 for daily 09:00 must not fire immediately for
        // yesterday's missed slot (daemon install also seeds last=now).
        None => occ.date_naive() == now.date_naive(),
        Some(l) => l < occ,
    }
}

fn cron_numbers(expr: &str) -> Option<[Vec<u64>; 5]> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return None;
    }
    let ranges = [(0u64, 59u64), (0, 23), (1, 31), (1, 12), (0, 6)];
    let mut out = [Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for (i, f) in fields.iter().enumerate() {
        let (lo, hi) = ranges[i];
        for part in f.split(',') {
            if part == "*" {
                out[i] = (lo..=hi).collect();
            } else if let Some((a, b)) = part.split_once('-') {
                let (a, b) = (a.parse::<u64>().ok()?, b.parse::<u64>().ok()?);
                out[i].extend(a..=b.min(hi));
            } else if let Some((a, step)) = part.split_once('/') {
                let step = step.parse::<u64>().ok()?.max(1);
                let start = if a == "*" { lo } else { a.parse::<u64>().ok()? };
                let mut v = start;
                while v <= hi {
                    out[i].push(v);
                    v += step;
                }
            } else {
                out[i].push(part.parse::<u64>().ok()?);
            }
        }
        if out[i].is_empty() {
            return None;
        }
    }
    // cron dow: 7 => Sunday(0)
    for d in out[4].iter_mut() {
        if *d == 7 {
            *d = 0;
        }
    }
    Some(out)
}

fn cron_matches(fields: &[Vec<u64>; 5], dt: &DateTime<Local>) -> bool {
    let dow = dt.weekday().num_days_from_sunday() as u64;
    fields[0].contains(&(dt.minute() as u64))
        && fields[1].contains(&(dt.hour() as u64))
        && fields[2].contains(&(dt.day() as u64))
        && fields[3].contains(&(dt.month() as u64))
        && fields[4].contains(&dow)
}

pub fn next_cron(expr: &str, from: DateTime<Local>) -> Option<DateTime<Local>> {
    let fields = cron_numbers(expr)?;
    // Scan minute by minute for up to 8 days (11,520 iterations).
    let mut cur = from + chrono::Duration::minutes(1);
    cur = cur.with_second(0)?.with_nanosecond(0)?;
    for _ in 0..11_520 {
        if cron_matches(&fields, &cur) {
            return Some(cur);
        }
        cur += chrono::Duration::minutes(1);
    }
    None
}

pub fn prev_cron(expr: &str, from: DateTime<Local>) -> Option<DateTime<Local>> {
    let fields = cron_numbers(expr)?;
    let mut cur = from.with_second(0)?.with_nanosecond(0)?;
    // include `from` itself when it is exactly on a match (second=0)
    for _ in 0..11_520 {
        if cron_matches(&fields, &cur) {
            return Some(cur);
        }
        cur -= chrono::Duration::minutes(1);
    }
    None
}

// ---------------- calendar (.ics) export ----------------

fn ics_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace('\n', "\\n")
}

fn ics_fold(line: &str) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    for c in line.chars() {
        if count == 73 {
            out.push_str("\r\n ");
            count = 0;
        }
        out.push(c);
        count += 1;
    }
    out
}

fn ics_dt(dt: &DateTime<Local>) -> String {
    dt.with_timezone(&chrono::Utc)
        .format("%Y%m%dT%H%M%SZ")
        .to_string()
}

fn rrule_for(r: &Routine) -> Option<String> {
    let s = r.schedule.as_ref()?;
    match s.kind.as_str() {
        "daily" => Some("FREQ=DAILY".into()),
        "weekly" => {
            let days = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
            let byday: Vec<&str> = s
                .weekdays
                .iter()
                .filter_map(|d| days.get(*d as usize).copied())
                .collect();
            if byday.is_empty() {
                Some("FREQ=WEEKLY".into())
            } else {
                Some(format!("FREQ=WEEKLY;BYDAY={}", byday.join(",")))
            }
        }
        "interval" => s
            .every_mins
            .or(r.every_mins)
            .filter(|m| *m > 0)
            .map(|m| format!("FREQ=MINUTELY;INTERVAL={m}")),
        "cron" => Some("FREQ=DAILY".into()), // approximation; see description
        _ => None,
    }
}

/// Render a subscribable/importable iCalendar for one bot: each routine
/// as a recurring event (next occurrence + RRULE), plus recent runs as
/// single events. Phones/desktops import this file once (iOS/Android/
/// Outlook all accept .ics), or subscribe by URL once the LAN feed
/// lands (see docs/PRESETS_AND_CALENDAR.md).
pub fn render_ics(
    bot: &Bot,
    routines: &[Routine],
    runs: &[RunRecord],
    now: DateTime<Local>,
) -> String {
    let stamp = ics_dt(&now);
    let mut out: Vec<String> = vec![
        "BEGIN:VCALENDAR".into(),
        "VERSION:2.0".into(),
        "PRODID:-//MCPrs//Bot Calendar//EN".into(),
        "CALSCALE:GREGORIAN".into(),
        format!("X-WR-CALNAME:{}", ics_escape(&bot.title())),
    ];
    for r in routines.iter().filter(|r| r.bot == bot.name) {
        let Some(start) = next_run(r, None, now) else {
            continue;
        };
        let end = start + chrono::Duration::minutes(30);
        out.push("BEGIN:VEVENT".into());
        out.push(format!("UID:{}@{}.mcprs.ics", r.name, bot.name));
        out.push(format!("DTSTAMP:{stamp}"));
        out.push(format!("DTSTART:{}", ics_dt(&start)));
        out.push(format!("DTEND:{}", ics_dt(&end)));
        if let Some(rule) = rrule_for(r) {
            out.push(format!("RRULE:{rule}"));
        }
        let summary = format!("{} {} — {}", bot.glyph(), r.name, bot.title());
        out.push(format!("SUMMARY:{}", ics_escape(&summary)));
        let mut desc = format!(
            "MCPrs routine · schedule {} · {} step(s) · approval {}",
            describe_schedule(r),
            r.steps.len(),
            if crate::routine_approved(r) {
                "approved"
            } else {
                "needs review"
            }
        );
        if r.schedule.as_ref().map(|s| s.kind.as_str()) == Some("cron") {
            desc.push_str(" · cron approximated as daily in calendar export");
        }
        out.push(format!("DESCRIPTION:{}", ics_escape(&desc)));
        out.push("END:VEVENT".into());
    }
    for rec in runs.iter().rev().take(50) {
        if rec.bot != bot.name {
            continue;
        }
        let Ok(parsed) = DateTime::parse_from_str(&rec.started_at, "%Y-%m-%dT%H:%M:%S%z") else {
            continue;
        };
        let start = parsed.with_timezone(&Local);
        out.push("BEGIN:VEVENT".into());
        out.push(format!("UID:{}@{}.mcprs.ics", rec.run_id, bot.name));
        out.push(format!("DTSTAMP:{stamp}"));
        out.push(format!("DTSTART:{}", ics_dt(&start)));
        out.push(format!(
            "DTEND:{}",
            ics_dt(&(start + chrono::Duration::minutes(10)))
        ));
        out.push(format!(
            "SUMMARY:{}",
            ics_escape(&format!("▶ {} — {}", rec.routine, rec.status))
        ));
        out.push("END:VEVENT".into());
    }
    out.push("END:VCALENDAR".into());
    let mut joined = out
        .iter()
        .map(|l| ics_fold(l))
        .collect::<Vec<_>>()
        .join("\r\n");
    joined.push_str("\r\n");
    joined
}

// ---------------- execution ----------------

pub struct Runtime<'a> {
    pub held_stdio: &'a mut HashMap<String, mcp::StdioConn>,
    pub http_pool: &'a mut HashMap<String, mcp::HttpConn>,
}

impl<'a> Runtime<'a> {
    pub fn new(
        held_stdio: &'a mut HashMap<String, mcp::StdioConn>,
        http_pool: &'a mut HashMap<String, mcp::HttpConn>,
    ) -> Self {
        Self {
            held_stdio,
            http_pool,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    Live,
    DryRun,
}

/// Execute one routine attempt. `llm` maps (rendered prompt, model
/// override) -> text. Tool steps go through the pooled/held runtime.
pub fn execute<F: FnMut(&str, &str) -> Result<String, String>>(
    bot: &Bot,
    routine: &Routine,
    runtime: &mut Runtime,
    mode: RunMode,
    run_index: u64,
    llm: &mut F,
) -> RunRecord {
    let started = now_local();
    let secs = started.timestamp().max(0) as u64;
    let run_id = format!("{}-{}-{secs}", routine.name, std::process::id());
    let model_label = crate::load_settings().model;
    let mut record = RunRecord {
        run_id: run_id.clone(),
        routine: routine.name.clone(),
        bot: bot.name.clone(),
        bot_color: routine.color.clone().if_empty_then(|| bot_color_hex(bot)),
        started_at: iso(&started),
        finished_at: String::new(),
        status: "success".into(),
        dry_run: mode == RunMode::DryRun,
        steps: vec![],
        error: String::new(),
        model: model_label,
    };
    trait IfEmpty {
        fn if_empty_then(self, f: impl FnOnce() -> String) -> String;
    }
    impl IfEmpty for String {
        fn if_empty_then(self, f: impl FnOnce() -> String) -> String {
            if self.trim().is_empty() {
                f()
            } else {
                self
            }
        }
    }

    let topics = routine_topic_list(bot, routine);
    let mut ctx = TemplateCtx {
        bot: bot.clone(),
        inputs: routine.inputs.clone(),
        outputs: HashMap::new(),
        run_date: started.format("%Y-%m-%d").to_string(),
        run_index,
        topic: rotating_topic(&topics, started.ordinal()),
    };

    let timeout = if routine.timeout_secs == 0 {
        600
    } else {
        routine.timeout_secs
    };
    let _ = timeout; // enforced between steps (MCP client has its own timeout)

    for (i, step) in routine.steps.iter().enumerate() {
        if now_local().signed_duration_since(started) > chrono::Duration::seconds(timeout as i64) {
            record.status = "failed".into();
            record.error = format!("routine timed out after {timeout}s at step {}", i + 1);
            break;
        }
        let kind = step.effective_kind().to_string();
        let step_id = if step.id.trim().is_empty() {
            format!("step{}", i + 1)
        } else {
            step.id.clone()
        };
        let mut result = StepResult {
            id: step_id.clone(),
            kind: kind.clone(),
            label: if kind == "llm" {
                "llm".to_string()
            } else {
                format!("{}.{}", step.connection, step.tool)
            },
            ok: true,
            output: String::new(),
            error: String::new(),
            rendered: String::new(),
        };
        let step_start = now_local();
        let outcome: Result<String, String> = match kind.as_str() {
            "llm" => {
                let prompt = render(&step.prompt, &ctx);
                result.rendered = prompt.clone();
                if mode == RunMode::DryRun {
                    Ok("[dry-run] LLM step not called. Rendered prompt:\n".to_string() + &prompt)
                } else {
                    llm(&prompt, &step.model)
                }
            }
            _ => {
                let args = render_value(&step.arguments, &ctx);
                result.rendered = serde_json::to_string_pretty(&args).unwrap_or_default();
                if mode == RunMode::DryRun {
                    dry_run_check(bot, step)
                } else {
                    crate::call_tool_pooled(bot, &step.connection, &step.tool, &args, runtime)
                }
            }
        };
        let _ = step_start;
        match outcome {
            Ok(text) => {
                result.output = text.clone();
                let key = if step.output_as.trim().is_empty() {
                    step_id.clone()
                } else {
                    step.output_as.trim().to_string()
                };
                ctx.outputs.insert(key.clone(), text.clone());
                ctx.outputs.insert(step_id.clone(), text);
            }
            Err(e) => {
                result.ok = false;
                result.error = e.clone();
                record.steps.push(result);
                record.status = "failed".into();
                record.error = e;
                break;
            }
        }
        record.steps.push(result);
    }
    if mode == RunMode::DryRun && record.status == "success" {
        record.status = "dry-run".into();
    }
    record.finished_at = iso(&now_local());
    record
}

/// Dry-run must not look green when the wiring is missing: verify the
/// connection exists, and the tool against the on-disk cache when one
/// is present. (Live runs fail loudly at call time either way.)
fn dry_run_check(bot: &Bot, step: &crate::Step) -> Result<String, String> {
    let Some(conn) = bot.connections.iter().find(|c| c.name == step.connection) else {
        return Err(format!(
            "connection '{}' does not exist on bot {}. Add it first (GUI: Connections → Popular presets, or mcprs connect add-{} {})",
            step.connection, bot.name, step.connection, bot.name
        ));
    };
    match &conn.tool_cache {
        Some(cache) if !cache.tools.is_empty() => {
            let known = cache.tools.iter().any(|tool| {
                tool.get("name").and_then(|n| n.as_str()) == Some(step.tool.as_str())
            });
            if known {
                Ok("[dry-run] tool step not called. Connection + tool verified against cache.".into())
            } else {
                Err(format!(
                    "tool '{}' is not in {}'s cached tools ({} cached at {}). Run Test/cache to refresh, or fix the tool name.",
                    step.tool,
                    conn.name,
                    cache.tools.len(),
                    cache.fetched_at
                ))
            }
        }
        _ => Ok("[dry-run] tool step not called. (Tool unverified — no cache yet; run Test/cache to verify.)".into()),
    }
}

fn routine_topic_list(bot: &Bot, routine: &Routine) -> Vec<String> {
    if let Some(arr) = routine.inputs.get("topics").and_then(|v| v.as_array()) {
        let v: Vec<String> = arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect();
        if !v.is_empty() {
            return v;
        }
    }
    bot.topics.clone()
}

/// Append a run record to runs.jsonl (line-buffered JSONL append).
pub fn append_run(dir: &std::path::Path, record: &RunRecord) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{e}"))?;
    let path = dir.join("runs.jsonl");
    let line = serde_json::to_string(record).map_err(|e| format!("{e}"))?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("{e}"))?;
    writeln!(f, "{line}").map_err(|e| format!("{e}"))?;
    let _ = f.sync_all();
    Ok(())
}

pub fn load_runs(dir: &std::path::Path) -> Vec<RunRecord> {
    let Ok(text) = std::fs::read_to_string(dir.join("runs.jsonl")) else {
        return vec![];
    };
    text.lines()
        .filter_map(|l| serde_json::from_str::<RunRecord>(l).ok())
        .collect()
}

pub fn describe_schedule(r: &Routine) -> String {
    if let Some(s) = &r.schedule {
        match s.kind.as_str() {
            "daily" => return format!("daily {}", s.at),
            "weekly" => {
                let days = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
                let names: Vec<&str> = s
                    .weekdays
                    .iter()
                    .filter_map(|d| days.get(*d as usize).copied())
                    .collect();
                return format!("weekly {} {}", names.join(","), s.at);
            }
            "cron" => return format!("cron {}", s.expr),
            "interval" => {
                if let Some(m) = s.every_mins.or(r.every_mins) {
                    return format!("every {m} min");
                }
            }
            _ => {}
        }
    }
    match r.every_mins {
        Some(0) | None => "every daemon check".to_string(),
        Some(m) => format!("every {m} min"),
    }
}

/// Approve-or-flag helper used after edits: stamps or marks needs_review.
pub fn refresh_approval(r: &mut Routine) {
    if r.approval_hash.is_empty() {
        // Legacy/unapproved: leave state as-is unless edited steps exist
        // without any hash — GUI explicitly approves via approve_routine.
        if r.approval_state.is_empty() {
            r.approval_state = "needs_review".into();
        }
        return;
    }
    if r.approval_hash == crate::routine_hash(r) {
        r.approval_state = "approved".into();
    } else {
        r.approval_state = "needs_review".into();
    }
}

pub fn mark_edited(r: &mut Routine) {
    if !r.approval_hash.is_empty() {
        r.approval_state = "needs_review".into();
    }
}

pub fn approve(r: &mut Routine) {
    approve_routine(r);
}

/// Can the daemon run this routine unattended right now?
pub fn daemon_can_run(r: &Routine, bot: &Bot) -> bool {
    r.enabled && bot.enabled && routine_approved(r)
}

#[allow(dead_code)]
fn _unused(_b: &Bot) {
    let _ = call_tool;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> TemplateCtx {
        let b = Bot {
            name: "demo".into(),
            display_name: "Demo Bot".into(),
            daily_focus: "ship the song".into(),
            topics: vec!["alpha".into(), "beta".into(), "gamma".into()],
            ..Default::default()
        };
        TemplateCtx {
            bot: b,
            inputs: serde_json::json!({"style": "folk", "topics": ["x", "y"]}),
            outputs: HashMap::from([(
                "draft".to_string(),
                "{\"title\":\"Hi\",\"n\":3}".to_string(),
            )]),
            run_date: "2026-12-11".into(),
            run_index: 2,
            topic: "beta".into(),
        }
    }

    #[test]
    fn renders_templates() {
        let c = ctx();
        assert_eq!(
            render("{{bot.name}}/{{bot.display_name}}", &c),
            "demo/Demo Bot"
        );
        assert_eq!(render("style={{inputs.style}}", &c), "style=folk");
        assert_eq!(
            render("{{steps.draft.output}}", &c),
            "{\"title\":\"Hi\",\"n\":3}"
        );
        assert_eq!(render("{{steps.draft.output.json.title}}", &c), "Hi");
        assert_eq!(
            render("{{bot.daily_focus}} {{run.date}} #{{run.index}}", &c),
            "ship the song 2026-12-11 #2"
        );
        assert_eq!(render("{{unknown.key}}end", &c), "end");
    }

    #[test]
    fn topic_rotates_by_day() {
        let topics = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(rotating_topic(&topics, 1), "b");
        assert_eq!(rotating_topic(&topics, 3), "a");
        assert_eq!(rotating_topic(&topics, 345), "a"); // 345 % 3 == 0
    }

    #[test]
    fn daily_next_and_due() {
        let r = Routine {
            schedule: Some(crate::Schedule {
                kind: "daily".into(),
                at: "09:00".into(),
                misfire: "run_once".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let from = Local
            .with_ymd_and_hms(2026, 12, 11, 8, 0, 0)
            .single()
            .unwrap();
        let next = next_run(&r, None, from).unwrap();
        assert_eq!(
            next.format("%Y-%m-%d %H:%M").to_string(),
            "2026-12-11 09:00"
        );
        // not due before 09:00, due after, not due again after a run at 09:05
        assert!(!is_due(&r, None, from));
        let after = Local
            .with_ymd_and_hms(2026, 12, 11, 10, 0, 0)
            .single()
            .unwrap();
        assert!(is_due(&r, None, after));
        let ran = Local
            .with_ymd_and_hms(2026, 12, 11, 9, 5, 0)
            .single()
            .unwrap();
        assert!(!is_due(&r, Some(ran), after));
    }

    #[test]
    fn cron_next() {
        let from = Local
            .with_ymd_and_hms(2026, 12, 11, 8, 0, 0)
            .single()
            .unwrap();
        let next = next_cron("30 9 * * *", from).unwrap();
        assert_eq!(next.format("%H:%M").to_string(), "09:30");
        let prev = prev_cron("30 9 * * *", from).unwrap();
        assert_eq!(
            prev.format("%Y-%m-%d %H:%M").to_string(),
            "2026-12-10 09:30"
        );
    }

    #[test]
    fn dry_run_chains_without_calling() {
        let bot = Bot {
            name: "demo".into(),
            topics: vec!["robots".into()],
            connections: vec![crate::Conn {
                name: "linkedin".into(),
                kind: "http".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let r = Routine {
            name: "post".into(),
            bot: "demo".into(),
            steps: vec![
                crate::Step {
                    id: "draft".into(),
                    kind: "llm".into(),
                    prompt: "Write about {{bot.topic}}".into(),
                    output_as: "post_text".into(),
                    ..Default::default()
                },
                crate::Step::tool_step(
                    "linkedin",
                    "create_post",
                    serde_json::json!({"text": "{{steps.draft.output}}"}),
                ),
            ],
            ..Default::default()
        };
        let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
        let mut pool: HashMap<String, mcp::HttpConn> = HashMap::new();
        let mut rt = Runtime::new(&mut held, &mut pool);
        let mut calls = 0;
        let rec = execute(&bot, &r, &mut rt, RunMode::DryRun, 1, &mut |_p, _m| {
            calls += 1;
            Ok("llm text".into())
        });
        assert_eq!(calls, 0);
        assert_eq!(rec.status, "dry-run");
        assert!(rec.steps[0].rendered.contains("robots"));
        assert!(rec.steps[1].rendered.contains("[dry-run]"));
    }

    #[test]
    fn dry_run_missing_connection_fails_loudly() {
        let bot = Bot {
            name: "demo".into(),
            ..Default::default()
        };
        let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
        let mut pool: HashMap<String, mcp::HttpConn> = HashMap::new();
        let mut rt = Runtime::new(&mut held, &mut pool);
        let r = Routine {
            name: "post".into(),
            bot: "demo".into(),
            steps: vec![crate::Step::tool_step(
                "linkedin",
                "linkedin_post_create",
                serde_json::json!({"text": "hi"}),
            )],
            ..Default::default()
        };
        let rec = execute(&bot, &r, &mut rt, RunMode::DryRun, 1, &mut |_p, _m| {
            Ok("unused".into())
        });
        assert_eq!(rec.status, "failed");
        assert!(rec.error.contains("does not exist"), "{}", rec.error);
    }

    #[test]
    fn ics_export_has_recurrence_and_escapes() {
        let bot = Bot {
            name: "demo".into(),
            display_name: "Demo, Bot".into(),
            ..Default::default()
        };
        let r = Routine {
            name: "daily-post".into(),
            bot: "demo".into(),
            schedule: Some(crate::Schedule {
                kind: "daily".into(),
                at: "09:00".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let now = Local
            .with_ymd_and_hms(2026, 12, 11, 8, 0, 0)
            .single()
            .unwrap();
        let ics = render_ics(&bot, &[r], &[], now);
        assert!(ics.contains("BEGIN:VCALENDAR"));
        assert!(ics.contains("RRULE:FREQ=DAILY"), "{ics}");
        assert!(ics.contains("UID:daily-post@demo.mcprs.ics"));
        assert!(ics.contains(r"X-WR-CALNAME:Demo\, Bot"), "{ics}");
        assert!(ics.ends_with("END:VCALENDAR\r\n"), "{ics}");
    }

    #[test]
    fn occurrences_daily_and_weekly() {
        let daily = Routine {
            schedule: Some(crate::Schedule {
                kind: "daily".into(),
                at: "09:00".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let from = Local
            .with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
            .single()
            .unwrap();
        let to = Local
            .with_ymd_and_hms(2027, 1, 1, 0, 0, 0)
            .single()
            .unwrap();
        let occ = routine_occurrences(&daily, None, from, to);
        assert_eq!(occ.len(), 31);
        assert_eq!(occ[0].format("%H:%M").to_string(), "09:00");

        let weekly = Routine {
            schedule: Some(crate::Schedule {
                kind: "weekly".into(),
                at: "10:00".into(),
                weekdays: vec![0], // Mondays
                ..Default::default()
            }),
            ..Default::default()
        };
        let occ = routine_occurrences(&weekly, None, from, to);
        assert_eq!(occ.len(), 4, "{occ:?}");
        assert!(occ.iter().all(|d| d.weekday() == chrono::Weekday::Mon));
    }
}
