//! grok-connect-bot — create a bot, connect it to MCP servers, hold the login
//! in real time, and repeat routine tasks. Cofi tools are built in, in Rust.
use grok_shared as cofi;
pub mod agent;
pub mod docs;
pub mod engine;
pub mod gui;
mod mcp;
mod oauth;
pub mod presets;
mod sites;
mod song;
pub mod tasks;
pub mod tools;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;

fn default_true() -> bool {
    true
}
fn default_approval() -> String {
    // Legacy routines (pre-v2 files) were user-created and ran via --yes /
    // explicit daemon install, so they migrate as approved.
    "approved".to_string()
}

/// Preset bot-package colors (hex). A bot's identity color follows it
/// everywhere in the GUI: cards, badges, routine rows, run rows.
pub const BOT_COLORS: &[&str] = &[
    "#3B82F6", "#8B5CF6", "#EC4899", "#F59E0B", "#10B981", "#06B6D4", "#EF4444", "#84CC16",
];

pub fn bot_color_index(name: &str) -> usize {
    let mut h: usize = 0;
    for b in name.bytes() {
        h = h.wrapping_mul(31).wrapping_add(b as usize);
    }
    h % BOT_COLORS.len()
}

/// Effective display color for a bot: its chosen color, else a stable
/// hash pick from the preset palette (so even legacy bots are coded).
pub fn bot_color_hex(bot: &Bot) -> String {
    if bot.color.trim().starts_with('#') && bot.color.trim().len() >= 7 {
        return bot.color.trim().to_string();
    }
    BOT_COLORS[bot_color_index(&bot.name)].to_string()
}

pub fn hex_to_rgb(hex: &str) -> (u8, u8, u8) {
    let h = hex.trim().trim_start_matches('#');
    if h.len() < 6 {
        return (59, 130, 246);
    }
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0);
    (p(0), p(2), p(4))
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Conn {
    pub name: String,
    pub kind: String, // cofi | stdio | http
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub token_env: Option<String>,
    #[serde(default)]
    pub auth: String, // none | token | oauth
    #[serde(default)]
    pub docs_url: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Env var *names* (never values) passed to a stdio server at spawn.
    #[serde(default)]
    pub env_names: Vec<String>,
    /// Static OAuth client_id for servers without dynamic registration.
    #[serde(default)]
    pub client_id: String,
    /// Env var *name* holding the OAuth client secret for confidential
    /// clients (e.g. Google). The secret value is never stored.
    #[serde(default)]
    pub client_secret_env: String,
    /// On-disk cache of this connection's discovered tools (schemas as
    /// returned by tools/list at fetch time). Ask/planning reads the
    /// cache first so the UI is instant and works offline; `connect
    /// cache` / Doctor→Test refreshes it.
    #[serde(default)]
    pub tool_cache: Option<ToolCache>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ToolCache {
    pub fetched_at: String,
    pub tools: Vec<serde_json::Value>,
}

impl Default for Conn {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: String::new(),
            command: vec![],
            url: None,
            token_env: None,
            auth: String::new(),
            docs_url: None,
            enabled: true,
            env_names: vec![],
            client_id: String::new(),
            client_secret_env: String::new(),
            tool_cache: None,
        }
    }
}

/// A bot as a total package: identity (display name, color, icon,
/// tagline), what it is told to focus on day to day (prompt + daily
/// focus + rotating topics), and its connections. Open the app, see
/// the package, retune it, close the app — the daemon keeps working.
#[derive(Clone, Serialize, Deserialize)]
pub struct Bot {
    pub name: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub connections: Vec<Conn>,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub tagline: String,
    /// Free-text "today's focus" — injected into LLM steps as
    /// {{bot.daily_focus}} so retuning the bot retunes every routine.
    #[serde(default)]
    pub daily_focus: String,
    /// Rotating topics for {{bot.topic}} / {{inputs.topic}}.
    #[serde(default)]
    pub topics: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Bot {
    pub fn title(&self) -> String {
        if self.display_name.trim().is_empty() {
            self.name.clone()
        } else {
            self.display_name.trim().to_string()
        }
    }
    pub fn glyph(&self) -> String {
        if self.icon.trim().is_empty() {
            "🤖".to_string()
        } else {
            self.icon.trim().to_string()
        }
    }
}

impl Default for Bot {
    fn default() -> Self {
        Self {
            name: String::new(),
            prompt: String::new(),
            connections: vec![],
            display_name: String::new(),
            color: String::new(),
            icon: String::new(),
            tagline: String::new(),
            daily_focus: String::new(),
            topics: vec![],
            enabled: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Schedule {
    /// interval | daily | weekly | cron
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub every_mins: Option<u64>,
    /// "HH:MM" local time for daily/weekly.
    #[serde(default)]
    pub at: String,
    /// 0=Mon..6=Sun for weekly.
    #[serde(default)]
    pub weekdays: Vec<u64>,
    /// 5-field cron expression (minute hour dom month dow, 0=Sun).
    #[serde(default)]
    pub expr: String,
    /// skip | run_once — what to do after downtime.
    #[serde(default)]
    pub misfire: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Step {
    #[serde(default)]
    pub id: String,
    /// tool | llm
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub connection: String,
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
    /// LLM steps: prompt template (may contain {{...}}).
    #[serde(default)]
    pub prompt: String,
    /// LLM steps: model override (empty = settings default).
    #[serde(default)]
    pub model: String,
    /// Store this step's output under this name for later steps.
    #[serde(default)]
    pub output_as: String,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: "tool".to_string(),
            connection: String::new(),
            tool: String::new(),
            arguments: serde_json::json!({}),
            prompt: String::new(),
            model: String::new(),
            output_as: String::new(),
        }
    }
}

impl Step {
    pub fn tool_step(connection: &str, tool: &str, arguments: serde_json::Value) -> Self {
        Self {
            id: format!("{connection}-{tool}"),
            kind: "tool".to_string(),
            connection: connection.to_string(),
            tool: tool.to_string(),
            arguments,
            ..Default::default()
        }
    }
    pub fn effective_kind(&self) -> &str {
        if self.kind.trim().is_empty() {
            "tool"
        } else {
            self.kind.trim()
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Routine {
    pub name: String,
    pub bot: String,
    #[serde(default)]
    pub every_mins: Option<u64>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub schedule: Option<Schedule>,
    /// Template inputs, e.g. {"topics": ["a","b"]} or {"style": "folk"}.
    #[serde(default)]
    pub inputs: serde_json::Value,
    /// approved | needs_review (hash mismatch or new routine).
    #[serde(default = "default_approval")]
    pub approval_state: String,
    /// sha256 of steps+schedule+inputs at approval time.
    #[serde(default)]
    pub approval_hash: String,
    #[serde(default)]
    pub retries: u32,
    /// Per-run timeout in seconds (0 = 600 default at run time).
    #[serde(default)]
    pub timeout_secs: u64,
    /// Identity color override for this routine (empty = bot color).
    #[serde(default)]
    pub color: String,
}

impl Default for Routine {
    fn default() -> Self {
        Self {
            name: String::new(),
            bot: String::new(),
            every_mins: None,
            steps: vec![],
            enabled: true,
            schedule: None,
            inputs: serde_json::json!({}),
            approval_state: "approved".to_string(),
            approval_hash: String::new(),
            retries: 0,
            timeout_secs: 0,
            color: String::new(),
        }
    }
}

/// App settings (provider/model), persisted in settings.json.
/// Secrets are referenced by env-var name only — never stored.
#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub provider_kind: String, // ollama | openai-compat
    #[serde(default)]
    pub provider_host: String,
    #[serde(default)]
    pub provider_base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key_env: String,
    #[serde(default)]
    pub default_bot: String,
    #[serde(default = "default_true")]
    pub notifications: bool,
    #[serde(default)]
    pub theme: String, // dark | light | system
    #[serde(default = "default_font_scale")]
    pub font_scale: f32,
    #[serde(default)]
    pub calendar_feed: bool,
    #[serde(default = "default_calendar_port")]
    pub calendar_port: u32,
    #[serde(default)]
    pub calendar_token: String,
}

fn default_font_scale() -> f32 {
    1.2
}
fn default_calendar_port() -> u32 {
    8787
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 2,
            provider_kind: "ollama".to_string(),
            provider_host: "http://localhost:11434".to_string(),
            provider_base_url: "https://api.openai.com/v1".to_string(),
            model: String::new(),
            api_key_env: "OPENAI_API_KEY".to_string(),
            default_bot: String::new(),
            notifications: true,
            theme: "dark".to_string(),
            font_scale: 1.2,
            calendar_feed: false,
            calendar_port: 8787,
            calendar_token: String::new(),
        }
    }
}

/// Minimal reader for stored (method 0) ZIPs — enough for archives
/// produced by export_state_zip (our own writer). Rejects anything else.
fn read_stored_zip(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    let mut off = 0usize;
    let rd16 = |b: &[u8], i: usize| -> Result<u16, String> {
        b.get(i..i + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]))
            .ok_or_else(|| "truncated zip".to_string())
    };
    let rd32 = |b: &[u8], i: usize| -> Result<u32, String> {
        b.get(i..i + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
            .ok_or_else(|| "truncated zip".to_string())
    };
    while off + 4 <= bytes.len() {
        let sig = rd32(bytes, off)?;
        if sig != 0x04034b50 {
            break; // central directory or end record
        }
        let method = rd16(bytes, off + 8)?;
        if method != 0 {
            return Err(
                "unsupported zip: only stored entries from mcprs state export are supported".into(),
            );
        }
        let comp = rd32(bytes, off + 18)? as usize;
        let nlen = rd16(bytes, off + 26)? as usize;
        let elen = rd16(bytes, off + 28)? as usize;
        let name_start = off + 30;
        let data_start = name_start + nlen + elen;
        let name = String::from_utf8_lossy(
            bytes
                .get(name_start..name_start + nlen)
                .ok_or("truncated zip")?,
        )
        .to_string();
        let data = bytes
            .get(data_start..data_start + comp)
            .ok_or("truncated zip")?
            .to_vec();
        out.push((name, data));
        off = data_start + comp;
    }
    if out.is_empty() {
        return Err("not a zip archive (or empty)".into());
    }
    Ok(out)
}

/// Export portable state (bots, routines, tasks, settings, runs) as a
/// stored ZIP. OAuth tokens are NEVER included; the calendar feed
/// token is stripped from the settings copy.
pub fn export_state_zip(path: &std::path::Path) -> Result<PathBuf, String> {
    if !home().join("bots.json").exists() {
        return Err("no state to export yet (no bots.json in the state folder)".into());
    }
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for name in ["bots.json", "routines.json", "tasks.json", "runs.jsonl"] {
        if let Ok(bytes) = std::fs::read(home().join(name)) {
            entries.push((name.to_string(), bytes));
        }
    }
    let mut settings = load_settings();
    settings.calendar_token = String::new();
    entries.push((
        "settings.json".to_string(),
        serde_json::to_string_pretty(&settings)
            .map_err(|e| format!("{e}"))?
            .into_bytes(),
    ));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{e}"))?;
    }
    std::fs::write(path, crate::docs::zip_store_owned(&entries)).map_err(|e| format!("{e}"))?;
    Ok(path.to_path_buf())
}

/// Import a state ZIP from export_state_zip. Only allowlisted entry
/// names are written; previous files are backed up first.
pub fn import_state_zip(path: &std::path::Path) -> Result<String, String> {
    const ALLOW: [&str; 5] = [
        "bots.json",
        "routines.json",
        "tasks.json",
        "settings.json",
        "runs.jsonl",
    ];
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let entries = read_stored_zip(&bytes)?;
    for (name, _) in &entries {
        if !ALLOW.contains(&name.as_str()) || name.contains('/') || name.contains("\\") {
            return Err(format!(
                "refusing unexpected entry '{name}' in state archive"
            ));
        }
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = home().join("backups").join(format!("pre-import-{secs}"));
    std::fs::create_dir_all(&backup).map_err(|e| format!("{e}"))?;
    let mut written = Vec::new();
    for (name, data) in &entries {
        let dest = home().join(name);
        if dest.exists() {
            let _ = std::fs::copy(&dest, backup.join(name));
        }
        let tmp = home().join(format!(".{name}.import-tmp"));
        std::fs::write(&tmp, data).map_err(|e| format!("{e}"))?;
        std::fs::rename(&tmp, &dest).map_err(|e| format!("{e}"))?;
        written.push(name.clone());
    }
    Ok(format!(
        "Imported {} file(s) ({}) from {}. Previous state backed up to {}. OAuth tokens were not part of the archive — sign in again where needed.",
        written.len(),
        written.join(", "),
        path.display(),
        backup.display()
    ))
}

pub fn load_settings() -> Settings {
    load("settings.json")
}

pub fn save_settings(s: &Settings) -> Result<(), String> {
    save("settings.json", s)
}

/// Resolve the effective provider config: settings file wins over env,
/// env wins over built-in defaults. Model falls back to a chat model
/// actually installed in Ollama when the configured one is missing.
pub fn provider_config() -> cofi::provider::ProviderConfig {
    let s = load_settings();
    let mut cfg = cofi::provider::ProviderConfig::default();
    if !s.provider_kind.is_empty() {
        cfg.kind = cofi::provider::ProviderKind::parse(&s.provider_kind);
    }
    if !s.provider_host.is_empty() {
        cfg.host = s.provider_host.clone();
    }
    if !s.provider_base_url.is_empty() {
        cfg.base_url = s.provider_base_url.clone();
    }
    if !s.model.is_empty() {
        cfg.model = s.model.clone();
    }
    if !s.api_key_env.is_empty() {
        cfg.api_key_env = s.api_key_env.clone();
    }
    if cfg.kind == cofi::provider::ProviderKind::Ollama {
        if let Ok(models) = cofi::provider::fetch_ollama_models(&cfg.host) {
            if let Some(picked) = cofi::provider::pick_chat_model(&models, &cfg.model) {
                cfg.model = picked;
            }
        }
    }
    cfg
}

/// Stamp a routine as approved for its current definition.
pub fn approve_routine(r: &mut Routine) {
    r.approval_hash = routine_hash(r);
    r.approval_state = "approved".to_string();
}

pub fn routine_hash(r: &Routine) -> String {
    let payload = serde_json::json!({
        "steps": r.steps, "schedule": r.schedule, "every_mins": r.every_mins,
        "inputs": r.inputs, "bot": r.bot,
    });
    let text = serde_json::to_string(&payload).unwrap_or_default();
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// A routine may run unattended (daemon) when approved and its hash
/// still matches. Legacy routines have an empty hash ⇒ approved.
pub fn routine_approved(r: &Routine) -> bool {
    if r.approval_state != "approved" {
        return false;
    }
    r.approval_hash.is_empty() || r.approval_hash == routine_hash(r)
}

fn home() -> PathBuf {
    if let Ok(d) = std::env::var("GROK_CONNECT_HOME") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    // Windows has no HOME by default — USERPROFILE is the equivalent.
    let h = std::env::var("HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("USERPROFILE").ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| ".".into());
    PathBuf::from(h).join(".grok-connect-bot")
}
fn load<T: for<'a> Deserialize<'a> + Default>(file: &str) -> T {
    load_from(&home(), file)
}

/// Load JSON from `dir/file`. Missing ⇒ default. Corrupt ⇒ the file is
/// moved aside to `<file>.corrupt-<epoch>` (never silently overwritten)
/// and default is returned; the next save starts a fresh valid file.
pub fn load_from<T: for<'a> Deserialize<'a> + Default>(dir: &std::path::Path, file: &str) -> T {
    let p = dir.join(file);
    let Ok(text) = std::fs::read_to_string(&p) else {
        return T::default();
    };
    match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let aside = dir.join(format!("{file}.corrupt-{secs}"));
            let _ = std::fs::rename(&p, aside);
            T::default()
        }
    }
}

fn save<T: Serialize>(file: &str, v: &T) -> Result<(), String> {
    save_to(&home(), file, v)
}

/// Atomic save: write temp file in the same dir, fsync, rename over.
/// Dir is 0700 and the file 0600 on Unix (state may sit next to secrets).
pub fn save_to<T: Serialize>(dir: &std::path::Path, file: &str, v: &T) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let text = serde_json::to_string_pretty(v).map_err(|e| format!("{e}"))?;
    let tmp = dir.join(format!(".{file}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, &text).map_err(|e| format!("{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&tmp) {
        let _ = f.sync_all();
    }
    std::fs::rename(&tmp, dir.join(file)).map_err(|e| format!("{e}"))
}
fn bots() -> Vec<Bot> {
    load("bots.json")
}
fn find_bot(name: &str) -> Result<Bot, String> {
    bots().into_iter().find(|b| b.name == name).ok_or_else(|| {
        format!("no bot named {name}. Create one: grok-connect-bot bot create {name}")
    })
}
fn held_token(bot: &Bot, conn: &Conn) -> Option<String> {
    if conn.auth == "oauth" {
        if let Ok(t) = oauth::fresh_token(&home(), &bot.name, &conn.name) {
            if t.is_some() {
                return t;
            }
        }
    }
    conn.token_env
        .as_ref()
        .and_then(|v| std::env::var(v).ok())
        .filter(|s| !s.trim().is_empty())
}

fn http_list_retry(bot: &Bot, conn: &Conn) -> Result<serde_json::Value, String> {
    let url = conn.url.as_deref().unwrap_or("");
    match mcp::http_list_tools(url, held_token(bot, conn).as_deref()) {
        Ok(v) => Ok(v),
        Err(e) if e.contains("401") && conn.auth == "oauth" => {
            let _ = oauth::force_refresh(&home(), &bot.name, &conn.name);
            match mcp::http_list_tools(url, held_token(bot, conn).as_deref()) {
                Ok(v) => Ok(v),
                Err(e2) => Err(format!(
                    "{e2} (still failing after a fresh login token was fetched. Run: login {} {})",
                    bot.name, conn.name
                )),
            }
        }
        Err(e) => Err(e),
    }
}

fn http_call_retry(
    bot: &Bot,
    conn: &Conn,
    tool: &str,
    args: &serde_json::Value,
) -> Result<String, String> {
    let url = conn.url.as_deref().unwrap_or("");
    match mcp::http_call_tool(url, held_token(bot, conn).as_deref(), tool, args) {
        Ok(v) => Ok(v),
        Err(e) if e.contains("401") && conn.auth == "oauth" => {
            let _ = oauth::force_refresh(&home(), &bot.name, &conn.name);
            match mcp::http_call_tool(url, held_token(bot, conn).as_deref(), tool, args) {
                Ok(v) => Ok(v),
                Err(e2) => Err(format!(
                    "{e2} (still failing after a fresh login token was fetched. Run: login {} {})",
                    bot.name, conn.name
                )),
            }
        }
        Err(e) => Err(e),
    }
}

/// Spawn a stdio MCP server with its configured env (values resolved
/// from env-var names) and stderr captured to logs/<conn>.stderr.log.
fn spawn_stdio(conn: &Conn) -> Result<mcp::StdioConn, String> {
    let env: Vec<(String, String)> = conn
        .env_names
        .iter()
        .filter_map(|name| std::env::var(name).ok().map(|v| (name.clone(), v)))
        .collect();
    let log = home()
        .join("logs")
        .join(format!("{}.stderr.log", conn.name));
    mcp::StdioConn::spawn_full(&conn.name, &conn.command, &env, Some(log))
}

fn list_tools(bot: &Bot, conn: &Conn) -> Result<serde_json::Value, String> {
    match conn.kind.as_str() {
        "cofi" => Ok(cofi::tool_defs()),
        "stdio" => {
            let mut c = spawn_stdio(conn)?;
            c.list_tools()
        }
        "http" => http_list_retry(bot, conn),
        k => Err(format!("unknown connection kind {k}")),
    }
}

fn run_routine(
    r: &Routine,
    held_map: &mut HashMap<String, mcp::StdioConn>,
) -> Result<Vec<String>, String> {
    run_routine_mode(r, held_map, engine::RunMode::Live)
}

fn run_routine_mode(
    r: &Routine,
    held_map: &mut HashMap<String, mcp::StdioConn>,
    mode: engine::RunMode,
) -> Result<Vec<String>, String> {
    let bot = find_bot(&r.bot)?;
    let mut pool: HashMap<String, mcp::HttpConn> = HashMap::new();
    let mut runtime = engine::Runtime::new(held_map, &mut pool);
    let mut llm = |prompt: &str, model: &str| llm_ask(prompt, model);
    let record = engine::execute(&bot, r, &mut runtime, mode, 1, &mut llm);
    let _ = engine::append_run(&home(), &record);
    let mut log: Vec<String> = record
        .steps
        .iter()
        .map(|s| {
            if s.ok {
                format!(
                    "step {}: {} -> {}",
                    s.id,
                    s.label,
                    s.output.chars().take(500).collect::<String>()
                )
            } else {
                format!("step {}: {} FAILED -> {}", s.id, s.label, s.error)
            }
        })
        .collect();
    if record.status == "failed" {
        return Err(if record.error.is_empty() {
            "routine failed".to_string()
        } else {
            record.error.clone()
        });
    }
    if log.is_empty() {
        log.push("routine had no steps".to_string());
    }
    Ok(log)
}

fn call_tool(
    bot: &Bot,
    conn_name: &str,
    tool: &str,
    args: &serde_json::Value,
    held: Option<&mut mcp::StdioConn>,
) -> Result<String, String> {
    let conn = bot
        .connections
        .iter()
        .find(|c| c.name == conn_name)
        .ok_or_else(|| format!("bot {} has no connection {conn_name}", bot.name))?;
    match conn.kind.as_str() {
        "cofi" => cofi::call_tool(tool, args),
        "stdio" => {
            if let Some(c) = held {
                c.call_tool(tool, args)
            } else {
                let mut c = spawn_stdio(conn)?;
                c.call_tool(tool, args)
            }
        }
        "http" => http_call_retry(bot, conn, tool, args),
        k => Err(format!("unknown connection kind {k}")),
    }
}

/// Call a tool through the engine runtime: held stdio connections are
/// reused, HTTP sessions are pooled (one initialize per connection),
/// with a single 401-refresh retry for OAuth connections.
pub fn call_tool_pooled(
    bot: &Bot,
    conn_name: &str,
    tool: &str,
    args: &serde_json::Value,
    runtime: &mut engine::Runtime,
) -> Result<String, String> {
    // Fresh idempotency key per run/step: a saved key must never repeat
    // or the service returns the first result (Suno lesson).
    let owned_args;
    let args = if let Some(obj) = args.as_object() {
        if obj.contains_key("idempotency_key") {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let mut m = obj.clone();
            m.insert(
                "idempotency_key".into(),
                serde_json::Value::String(format!("mcprs-{secs}-{}", std::process::id())),
            );
            owned_args = serde_json::Value::Object(m);
            &owned_args
        } else {
            args
        }
    } else {
        args
    };
    let conn = bot
        .connections
        .iter()
        .find(|c| c.name == conn_name)
        .ok_or_else(|| format!("bot {} has no connection {conn_name}", bot.name))?
        .clone();
    match conn.kind.as_str() {
        "cofi" => cofi::call_tool(tool, args),
        "stdio" => {
            if let Some(c) = runtime.held_stdio.get_mut(conn_name) {
                c.call_tool(tool, args)
            } else {
                let mut c = spawn_stdio(&conn)?;
                c.call_tool(tool, args)
            }
        }
        "http" => {
            let url = conn.url.clone().unwrap_or_default();
            let key = format!("{}/{}", bot.name, conn.name);
            let token = held_token(bot, &conn);
            if !runtime.http_pool.contains_key(&key) {
                let c = mcp::HttpConn::connect(&url, token.as_deref())?;
                runtime.http_pool.insert(key.clone(), c);
            }
            let pooled = runtime.http_pool.get_mut(&key).expect("just inserted");
            match pooled.call_tool(tool, args) {
                Ok(v) => Ok(v),
                Err(e) if e.contains("401") && conn.auth == "oauth" => {
                    let _ = oauth::force_refresh(&home(), &bot.name, &conn.name);
                    runtime.http_pool.remove(&key);
                    let fresh = held_token(bot, &conn);
                    let mut c = mcp::HttpConn::connect(&url, fresh.as_deref())?;
                    let out = c.call_tool(tool, args);
                    runtime.http_pool.insert(key, c);
                    out
                }
                Err(e) => Err(e),
            }
        }
        k => Err(format!("unknown connection kind {k}")),
    }
}

/// LLM caller default for engine/ask: provider from settings (Ollama
/// catalog-aware, or OpenAI-compatible BYOK), optional model override.
pub fn llm_ask(prompt: &str, model_override: &str) -> Result<String, String> {
    let mut cfg = provider_config();
    if !model_override.trim().is_empty() {
        cfg.model = model_override.trim().to_string();
    }
    cofi::provider::chat(&cfg, "", prompt)
}

pub use crate::sites::{analyze_site, doc_hints, save_site, save_site_confirmed, SitePlan};
pub use crate::song::{
    build_create_args, clip_ids, flag_value, json_arg, read_value, simple_mode_description,
    song_command,
};

/// Days between a cache's `fetched_at` date prefix (YYYY-MM-DD…) and today.
pub fn tool_cache_age_days(fetched_at: &str) -> Option<i64> {
    let d = chrono::NaiveDate::parse_from_str(fetched_at.get(..10)?, "%Y-%m-%d").ok()?;
    Some((chrono::Local::now().date_naive() - d).num_days())
}

/// A cached tool list older than ~6 months is stale: MCP servers change
/// their tools, so the UI/doctor flag it instead of presenting it as current.
pub fn tool_cache_is_stale(fetched_at: &str) -> bool {
    matches!(tool_cache_age_days(fetched_at), Some(days) if days > 180)
}

pub fn tool_cache_age_note(fetched_at: &str) -> String {
    match tool_cache_age_days(fetched_at) {
        Some(days) if days > 180 => format!(
            "⚠ tool list is {days} days old (fetched {fetched_at}) — over 6 months, refresh it (Test)"
        ),
        Some(days) => format!("tool list {days} day(s) old (fetched {fetched_at})"),
        None => format!("tool list fetched {fetched_at}"),
    }
}

/// Fetch a connection's tools live and persist them as its cache.
/// Returns the tool count. Used by `connect cache` and the GUI Test button.
pub fn refresh_tool_cache(bot_name: &str, conn_name: &str) -> Result<usize, String> {
    let bot = find_bot(bot_name)?;
    let conn = bot
        .connections
        .iter()
        .find(|c| c.name == conn_name)
        .ok_or_else(|| format!("bot {bot_name} has no connection {conn_name}"))?
        .clone();
    let tools = list_tools(&bot, &conn)?;
    let arr = tools.as_array().cloned().unwrap_or_default();
    let count = arr.len();
    let mut list = bots();
    if let Some(b) = list.iter_mut().find(|b| b.name == bot_name) {
        if let Some(c) = b.connections.iter_mut().find(|c| c.name == conn_name) {
            c.tool_cache = Some(ToolCache {
                fetched_at: engine::iso(&engine::now_local()),
                tools: arr,
            });
        }
    }
    save("bots.json", &list)?;
    Ok(count)
}

fn gather_tools(bot: &Bot) -> (Vec<(String, serde_json::Value)>, Vec<String>) {
    let mut out = Vec::new();
    let mut failed = Vec::new();
    for conn in &bot.connections {
        if !conn.enabled {
            continue;
        }
        // Cache first: planning stays instant/offline-capable. Refresh
        // explicitly (`connect cache`, Doctor→Test) when servers change.
        if let Some(cache) = &conn.tool_cache {
            if !cache.tools.is_empty() {
                for tool in &cache.tools {
                    out.push((conn.name.clone(), tool.clone()));
                }
                continue;
            }
        }
        match list_tools(bot, conn) {
            Ok(tools) => {
                if let Some(arr) = tools.as_array() {
                    for t in arr {
                        out.push((conn.name.clone(), t.clone()));
                    }
                }
            }
            Err(e) => failed.push(format!("{}: {e}", conn.name)),
        }
    }
    (out, failed)
}

fn parse_plan(text: &str) -> Option<serde_json::Value> {
    // Preferred shape: {"calls":[...]}
    if let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) {
        if end > start {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text[start..=end]) {
                if v.get("calls").and_then(|c| c.as_array()).is_some() {
                    return Some(v);
                }
            }
        }
    }
    // Weak local models often reply with a bare array of calls.
    if let (Some(start), Some(end)) = (text.find('['), text.rfind(']')) {
        if end > start {
            if let Ok(arr) = serde_json::from_str::<serde_json::Value>(&text[start..=end]) {
                if arr.is_array() {
                    return Some(serde_json::json!({"calls": arr}));
                }
            }
        }
    }
    None
}

fn execute_plan(
    bot: &Bot,
    plan: &serde_json::Value,
    held: &mut HashMap<String, mcp::StdioConn>,
) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(calls) = plan.get("calls").and_then(|c| c.as_array()) {
        for call in calls {
            let conn = call
                .get("connection")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let tool = call.get("tool").and_then(|v| v.as_str()).unwrap_or("");
            let args = call
                .get("arguments")
                .cloned()
                .unwrap_or(serde_json::json!({}));
            let held_conn = held.get_mut(conn);
            match call_tool(bot, conn, tool, &args, held_conn) {
                Ok(text) => out.push(format!(
                    "{conn}.{tool} -> {}",
                    text.chars().take(1200).collect::<String>()
                )),
                Err(e) => out.push(format!("{conn}.{tool} FAILED -> {e}")),
            }
        }
    }
    out
}

/// Execute an exact, previously-previewed plan (GUI Ask "Run plan").
/// Validates every call against the bot's real tools first, then runs
/// precisely those calls — the model does not re-plan.
pub fn execute_approved_plan(
    bot_name: &str,
    plan: &serde_json::Value,
    task_for_summary: &str,
) -> Result<String, String> {
    let bot = find_bot(bot_name)?;
    let (tools, _failed) = gather_tools(&bot);
    let valid: Vec<(String, String)> = tools
        .iter()
        .filter_map(|(c, tv)| {
            tv.get("name")
                .and_then(|n| n.as_str())
                .map(|n| (c.clone(), n.to_string()))
        })
        .collect();
    let mut planned: Vec<crate::agent::PlannedCall> = Vec::new();
    if let Some(calls) = plan.get("calls").and_then(|c| c.as_array()) {
        for call in calls {
            planned.push(crate::agent::PlannedCall {
                connection: call
                    .get("connection")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                tool: call
                    .get("tool")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                arguments: call
                    .get("arguments")
                    .cloned()
                    .unwrap_or(serde_json::json!({})),
            });
        }
    }
    if planned.is_empty() {
        return Err("approved plan has no calls to run".into());
    }
    crate::agent::validate_planned(&planned, &valid)?;
    let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
    let results = execute_plan(&bot, plan, &mut held);
    let joined = results.join("\n");
    let cfg = provider_config();
    let summary_prompt = format!("Task: {task_for_summary}\nTool results:\n{joined}\nAnswer the task in plain, brief words using only these results.");
    let answer = cofi::provider::chat(&cfg, "", &summary_prompt).unwrap_or_else(|_| joined.clone());
    Ok(format!("Answer:\n{answer}\n\nTool results:\n{joined}"))
}

fn ask_bot(bot_name: &str, task: &str, yes: bool) -> Result<String, String> {
    let bot = find_bot(bot_name)?;
    let (tools, failed) = gather_tools(&bot);
    // Never fake it: if the task names a service whose tools failed to load, stop.
    let lower = task.to_lowercase();
    for f in &failed {
        let name = f.split(':').next().unwrap_or("").trim().to_lowercase();
        if !name.is_empty() && lower.contains(&name) {
            return Err(format!("Cannot do that task: the {name} connection gave no tools. {f}. Fix the login first (login {bot_name} {name}), then run: tools {bot_name}"));
        }
    }
    if tools.is_empty() {
        if failed.is_empty() {
            return Err(format!(
                "this bot has no working tools (no enabled connections with tools). Add one in Connections (presets are one click) or: mcprs connect add-cofi {bot_name}"
            ));
        }
        return Err(format!(
            "this bot has no working tools. Failed: {}. Run: connect test <bot>",
            failed.join("; ")
        ));
    }
    let warn = if failed.is_empty() {
        String::new()
    } else {
        format!(
            "\nNote: these connections gave no tools and were not used: {}",
            failed.join("; ")
        )
    };
    let valid: Vec<(String, String)> = tools
        .iter()
        .filter_map(|(c, tv)| {
            tv.get("name")
                .and_then(|n| n.as_str())
                .map(|n| (c.clone(), n.to_string()))
        })
        .collect();
    let cfg = provider_config();

    // --- Native tool-calling loop (Ollama / OpenAI-compatible) ---
    let (specs, fn_map) = crate::agent::build_tool_specs(&tools);
    let system = {
        let base = if bot.prompt.trim().is_empty() {
            "You are MCPrs, a bot that completes tasks with tools."
        } else {
            bot.prompt.trim()
        };
        format!("{base}\nUse the provided tools when they fit the task. Use only these tools. If no tool fits, answer directly with no tool calls.")
    };
    let history = vec![
        cofi::provider::ChatMessage::new("system", system),
        cofi::provider::ChatMessage::new("user", task.to_string()),
    ];
    let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
    let mut pool: HashMap<String, mcp::HttpConn> = HashMap::new();
    let mut runtime = engine::Runtime::new(&mut held, &mut pool);
    let turn = |msgs: &[cofi::provider::ChatMessage],
                specs: &[cofi::provider::ToolSpec]|
     -> Result<cofi::provider::ChatOutcome, String> {
        cofi::provider::chat_with_tools(&cfg, msgs, specs)
    };
    let exec = |conn: &str, tool: &str, args: &serde_json::Value| {
        call_tool_pooled(&bot, conn, tool, args, &mut runtime)
    };
    match crate::agent::run_loop(turn, exec, history, &specs, &fn_map, &valid, yes) {
        Ok(res) => {
            if !yes {
                if let Some(preview) = &res.preview {
                    return Ok(format!(
                        "Plan (preview only, add --yes to run it):\n{preview}{warn}"
                    ));
                }
                return Ok(format!("Answer:\n{}{warn}", res.answer));
            }
            if res.calls_made.is_empty() {
                return Ok(format!(
                    "{}{warn}",
                    if res.answer.trim().is_empty() {
                        "Plan had no tool calls.".to_string()
                    } else {
                        res.answer.clone()
                    }
                ));
            }
            let joined = res.results.join("\n");
            let answer = if res.answer.trim().is_empty() {
                joined.clone()
            } else {
                res.answer.clone()
            };
            return Ok(format!(
                "Answer:\n{answer}\n\nTool results:\n{joined}{warn}"
            ));
        }
        Err(e) if e.starts_with("native-failed:") => {
            // Model/provider does not support native tools yet (or the
            // first call failed): fall back to the JSON-plan path below.
            let _ = e;
        }
        Err(e) => return Err(e),
    }

    // --- JSON-plan fallback (models without native tool calling) ---
    let model = cfg.model.clone();
    let mut tool_text = String::new();
    for (conn, tool) in &tools {
        tool_text.push_str(&format!(
            "- {conn}.{} args={}\n",
            tool.get("name").and_then(|v| v.as_str()).unwrap_or("?"),
            tool.get("inputSchema")
                .map(|s| s.to_string())
                .unwrap_or_default()
        ));
    }
    let prompt = format!("You plan tool calls. Reply with JSON only, no prose.\nShape: {{\"calls\":[{{\"connection\":\"cofi\",\"tool\":\"kb_list\",\"arguments\":{{}}}}]}}\nUse only these tools:\n{tool_text}\nTask: {task}\nIf no tool fits, reply {{\"calls\":[]}}.");
    let raw = cofi::provider::chat(&cfg, "", &prompt).map_err(|e| {
        format!(
            "ask model ({model}) failed both native tool-calling and JSON planning: {e}. Provider: {}",
            cfg.describe()
        )
    })?;
    let Some(plan) = parse_plan(&raw) else {
        return Ok(format!(
            "The model did not give a tool plan. Raw reply:\n{raw}"
        ));
    };
    let pretty = serde_json::to_string_pretty(&plan).unwrap_or_default();
    if !yes {
        return Ok(format!(
            "Plan (preview only, add --yes to run it):\n{pretty}{warn}"
        ));
    }
    // Validate every planned call against the tools actually gathered.
    let mut planned: Vec<crate::agent::PlannedCall> = Vec::new();
    if let Some(calls) = plan.get("calls").and_then(|c| c.as_array()) {
        for call in calls {
            planned.push(crate::agent::PlannedCall {
                connection: call
                    .get("connection")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                tool: call
                    .get("tool")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                arguments: call
                    .get("arguments")
                    .cloned()
                    .unwrap_or(serde_json::json!({})),
            });
        }
    }
    crate::agent::validate_planned(&planned, &valid)?;
    let mut held2: HashMap<String, mcp::StdioConn> = HashMap::new();
    let results = execute_plan(&bot, &plan, &mut held2);
    if results.is_empty() {
        return Ok(format!("Plan had no tool calls.\n{pretty}"));
    }
    let joined = results.join("\n");
    let summary_prompt = format!("Task: {task}\nTool results:\n{joined}\nAnswer the task in plain, brief words using only these results.");
    let answer = cofi::provider::chat(&cfg, "", &summary_prompt).unwrap_or_else(|_| joined.clone());
    Ok(format!(
        "Answer:\n{answer}\n\nTool results:\n{joined}{warn}"
    ))
}

#[cfg(unix)]
fn pid_alive(pid: i32) -> bool {
    pid > 0 && unsafe { libc::kill(pid, 0) == 0 }
}
#[cfg(not(unix))]
fn pid_alive(_pid: i32) -> bool {
    false
}

fn daemon(bot_name: &str, max_ticks: Option<u64>, tick_secs: u64) -> Result<String, String> {
    let bot0 = find_bot(bot_name)?;
    // Single-flight lock: a second daemon for the same bot says so
    // instead of double-spending credits / double-posting.
    let lock_path = home().join(format!("daemon-{bot_name}.lock"));
    let _ = std::fs::create_dir_all(home());
    // Stale-lock recovery: launchd bootout kills the old daemon without
    // cleanup, so a leftover lock whose PID is dead is removed here
    // (KeepAlive relaunches us, and we self-heal instead of exit-looping).
    if lock_path.exists() {
        let stale = std::fs::read_to_string(&lock_path)
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .map(|pid| !pid_alive(pid))
            .unwrap_or(true);
        if stale {
            let _ = std::fs::remove_file(&lock_path);
        }
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
    {
        Ok(mut f) => {
            let _ = writeln!(f, "{}", std::process::id());
        }
        Err(_) => {
            return Err(format!(
                "a daemon for bot {bot_name} is already running (lock: {}). Stop it first, or remove the lock if it is stale.",
                lock_path.display()
            ));
        }
    }
    let result = daemon_loop(bot_name, &bot0, max_ticks, tick_secs);
    let _ = std::fs::remove_file(&lock_path);
    result
}

#[derive(serde::Deserialize, serde::Serialize, Default)]
struct RetryState {
    #[serde(default)]
    attempts: HashMap<String, u32>,
    #[serde(default)]
    next_try: HashMap<String, u64>,
}

/// Best-effort OS notification (macOS Notification Center via
/// osascript, Linux notify-send). Failures are silent by design.
pub fn notify_user(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            esc(body),
            esc(title)
        );
        let _ = std::process::Command::new("osascript")
            .args(["-e", &script])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("notify-send")
            .arg(title)
            .arg(body)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (title, body);
    }
}

pub fn ensure_calendar_token() -> String {
    let mut s = load_settings();
    if s.calendar_token.is_empty() {
        let buf = crate::oauth::rand_bytes(16);
        s.calendar_token = buf.iter().map(|b| format!("{b:02x}")).collect();
        let _ = save_settings(&s);
    }
    s.calendar_token
}

pub fn lan_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("8.8.8.8:80")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".to_string())
}

pub fn calendar_feed_url(bot_name: &str) -> Option<String> {
    let s = load_settings();
    if !s.calendar_feed || s.calendar_token.is_empty() {
        return None;
    }
    Some(format!(
        "http://{}:{}/mcprs/{}-{}.ics",
        lan_ip(),
        s.calendar_port,
        bot_name,
        s.calendar_token
    ))
}

/// Serve this bot's .ics on the LAN for calendar-app subscriptions.
/// Read-only, token-in-path capability URL (see PRESETS_AND_CALENDAR.md).
fn start_calendar_feed(bot_name: String) {
    let settings = load_settings();
    let port = settings.calendar_port;
    let token = ensure_calendar_token();
    std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};
        let listener = match std::net::TcpListener::bind(format!("0.0.0.0:{port}")) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[calendar-feed] bind :{port} failed: {e}");
                return;
            }
        };
        eprintln!("[calendar-feed] serving mcprs-{bot_name}.ics on :{port}");
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let bot_c = bot_name.clone();
            let tok_c = token.clone();
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .split('?')
                    .next()
                    .unwrap_or("")
                    .to_string();
                let expected = format!("/mcprs/{bot_c}-{tok_c}.ics");
                if path == expected {
                    let (status, body) = match find_bot(&bot_c) {
                        Ok(bot) => {
                            let routines: Vec<Routine> = load("routines.json");
                            let runs = engine::load_runs(&home());
                            (
                                "200 OK",
                                engine::render_ics(&bot, &routines, &runs, engine::now_local()),
                            )
                        }
                        Err(_) => ("404 Not Found", String::new()),
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.0 {status}\r\nContent-Type: text/calendar; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                } else {
                    let _ = write!(
                        stream,
                        "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n"
                    );
                }
            });
        }
    });
}

fn daemon_loop(
    bot_name: &str,
    bot0: &Bot,
    max_ticks: Option<u64>,
    tick_secs: u64,
) -> Result<String, String> {
    let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
    let mut pool: HashMap<String, mcp::HttpConn> = HashMap::new();
    for conn in &bot0.connections {
        if conn.kind == "stdio" {
            if let Ok(c) = spawn_stdio(conn) {
                println!("held: {}", conn.name);
                held.insert(conn.name.clone(), c);
            }
        }
    }
    if load_settings().calendar_feed {
        start_calendar_feed(bot_name.to_string());
    }
    let mut last: HashMap<String, u64> = load("daemon_state.json");
    let mut retry: RetryState = load("daemon_retry.json");
    let tick = tick_secs.max(1);
    let mut count: u64 = 0;
    let mut skip_logged: std::collections::HashSet<String> = Default::default();
    println!(
        "MCPrs daemon for bot {bot_name}: tick {tick}s, Ctrl+C stops. OAuth tokens refresh on their own. Only approved, enabled routines run."
    );
    loop {
        count += 1;
        let now_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let now_local = engine::now_local();
        // Reload bot each tick so GUI edits (focus/paused) apply live.
        let bot = find_bot(bot_name).unwrap_or_else(|_| bot0.clone());
        let routines: Vec<Routine> = load::<Vec<Routine>>("routines.json")
            .into_iter()
            .filter(|r| r.bot == bot_name)
            .collect();
        for r in &routines {
            let last_dt = last.get(&r.name).and_then(|e| {
                chrono::TimeZone::timestamp_opt(&chrono::Local, *e as i64, 0).single()
            });
            if !engine::is_due(r, last_dt, now_local) {
                continue;
            }
            if let Some(nt) = retry.next_try.get(&r.name) {
                if now_epoch < *nt {
                    continue;
                }
            }
            if !engine::daemon_can_run(r, &bot) {
                if skip_logged.insert(r.name.clone()) {
                    println!(
                        "[daemon] {} skipped: {} (enable the bot/routine and approve its current definition to run unattended)",
                        r.name,
                        if !bot.enabled { "bot is paused".to_string() } else if !r.enabled { "routine disabled".to_string() } else if r.approval_state != "approved" { format!("needs review (approval_state={})", r.approval_state) } else { format!("approval hash mismatch (stored {}..., computed {}...)", r.approval_hash.chars().take(8).collect::<String>(), crate::routine_hash(r).chars().take(8).collect::<String>()) }
                    );
                }
                continue;
            }
            skip_logged.remove(&r.name);
            let mut runtime = engine::Runtime::new(&mut held, &mut pool);
            let mut llm = |prompt: &str, model: &str| llm_ask(prompt, model);
            let record = engine::execute(&bot, r, &mut runtime, engine::RunMode::Live, 1, &mut llm);
            let _ = engine::append_run(&home(), &record);
            if record.status == "failed" {
                println!("[daemon] {} FAILED: {}", r.name, record.error);
                if load_settings().notifications {
                    notify_user(
                        &format!("MCPrs · {} failed", r.name),
                        &format!(
                            "{}: {}",
                            bot.title(),
                            record.error.chars().take(160).collect::<String>()
                        ),
                    );
                }
                let attempts = retry.attempts.entry(r.name.clone()).or_insert(0);
                *attempts += 1;
                if *attempts <= r.retries {
                    let backoff = [60u64, 300, 900, 3600];
                    let wait = backoff[((*attempts - 1) as usize).min(backoff.len() - 1)];
                    retry.next_try.insert(r.name.clone(), now_epoch + wait);
                    println!(
                        "[daemon] {} retry {}/{} in {}s",
                        r.name, attempts, r.retries, wait
                    );
                } else {
                    // Give up until the next scheduled occurrence.
                    retry.attempts.remove(&r.name);
                    retry.next_try.remove(&r.name);
                    last.insert(r.name.clone(), now_epoch);
                }
            } else {
                for s in &record.steps {
                    println!(
                        "[daemon] {} {}: {}",
                        r.name,
                        s.label,
                        s.output.chars().take(300).collect::<String>()
                    );
                }
                retry.attempts.remove(&r.name);
                retry.next_try.remove(&r.name);
                last.insert(r.name.clone(), now_epoch);
                if load_settings().notifications {
                    notify_user(
                        &format!("MCPrs · {} done", r.name),
                        &format!("{} finished successfully.", bot.title()),
                    );
                }
            }
            let _ = save("daemon_state.json", &last);
            let _ = save("daemon_retry.json", &retry);
        }
        if let Some(max) = max_ticks {
            if count >= max {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(tick));
    }
    Ok(format!("Daemon stopped after {count} tick(s)."))
}

fn launch_label(bot: &str) -> String {
    format!("com.grokconnectbot.{bot}")
}

fn plist_path(bot: &str) -> PathBuf {
    let h = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(h)
        .join("Library/LaunchAgents")
        .join(format!("{}.plist", launch_label(bot)))
}

fn plist_text(bot: &str) -> String {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "grok-connect-bot".into());
    let state = home();
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n<key>Label</key><string>{}</string>\n<key>ProgramArguments</key><array><string>{exe}</string><string>daemon</string><string>{bot}</string></array>\n<key>WorkingDirectory</key><string>{}</string>\n<key>EnvironmentVariables</key><dict><key>PATH</key><string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin</string><key>GROK_CONNECT_HOME</key><string>{}</string></dict>\n<key>RunAtLoad</key><true/>\n<key>KeepAlive</key><true/>\n<key>StandardOutPath</key><string>{}/daemon-{bot}.log</string>\n<key>StandardErrorPath</key><string>{}/daemon-{bot}.log</string>\n</dict>\n</plist>\n", launch_label(bot), state.display(), state.display(), state.display(), state.display())
}

fn launchctl(args: &[&str]) -> String {
    match std::process::Command::new("launchctl").args(args).output() {
        Ok(o) => {
            let mut s = String::from_utf8_lossy(&o.stdout).to_string();
            s.push_str(&String::from_utf8_lossy(&o.stderr));
            s.trim().to_string()
        }
        Err(e) => format!("launchctl failed: {e}"),
    }
}

fn daemon_install(bot: &str) -> Result<String, String> {
    let _ = find_bot(bot)?;
    let path = plist_path(bot);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{e}"))?;
    }
    std::fs::write(&path, plist_text(bot)).map_err(|e| format!("{e}"))?;
    // Seed the schedule from now, so install does not spend a song at once.
    let mut last: HashMap<String, u64> = load("daemon_state.json");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let routines: Vec<Routine> = load("routines.json");
    for r in routines.iter().filter(|r| r.bot == bot) {
        last.entry(r.name.clone()).or_insert(now);
    }
    let _ = save("daemon_state.json", &last);
    let uid = std::process::Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "501".into());
    let domain = format!("gui/{uid}");
    let _ = launchctl(&["bootout", &domain, &path.display().to_string()]);
    let boot = launchctl(&["bootstrap", &domain, &path.display().to_string()]);
    let list = launchctl(&["list", &launch_label(bot)]);
    Ok(format!("Always-on is set for bot {bot}.\nJob: {}\nFile: {}\nThe first routine time counts from now, so no song is spent at install.\nlaunchctl: {boot}\n{list}", launch_label(bot), path.display()))
}

fn daemon_status(bot: &str) -> String {
    let list = launchctl(&["list", &launch_label(bot)]);
    let log_path = home().join(format!("daemon-{bot}.log"));
    let tail = std::fs::read_to_string(&log_path)
        .map(|t| {
            t.lines()
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_else(|_| "(no log yet)".into());
    format!(
        "Job {}:\n{}\n\nLast log lines ({}):\n{}",
        launch_label(bot),
        if list.is_empty() {
            "not loaded".into()
        } else {
            list
        },
        log_path.display(),
        tail
    )
}

fn daemon_uninstall(bot: &str) -> String {
    let path = plist_path(bot);
    let uid = std::process::Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "501".into());
    let out = launchctl(&[
        "bootout",
        &format!("gui/{uid}"),
        &path.display().to_string(),
    ]);
    let _ = std::fs::remove_file(&path);
    format!("Always-on is off for bot {bot}. The job file was removed.\n{out}")
}

fn usage() -> &'static str {
    "MCPrs — create a bot package, connect it to MCP, hold login, repeat routines\n\n\
Usage:\n  mcprs --check\n  mcprs bot create <name> [--prompt \"...\"]\n  mcprs bot list\n  mcprs connect add-cofi <bot>\n  mcprs connect build <bot> <name> <mcp-url> [docs-url]\n  mcprs connect add-stdio <bot> <name> -- <command...>\n  mcprs connect add-http <bot> <name> <url> [--token-env VAR]\n  mcprs connect add-suno <bot>  (https://api.suno.com/mcp, OAuth sign-in)\n  mcprs connect add-replit <bot>  (https://mcp.replit.com/server/mcp, OAuth)\n  mcprs connect presets  (popular MCPs: github, notion, linkedin, youtube, tiktok, x, spotify, figma...)\n  mcprs connect add-<preset> <bot>\n  mcprs login <bot> <connection> [--token-env VAR]\n  mcprs ask <bot> TASK [--yes]\n  mcprs daemon <bot> [--ticks N] [--tick-secs S]\n  mcprs daemon install <bot>  (always-on Mac job)\n  mcprs daemon status <bot>\n  mcprs daemon uninstall <bot>\n  mcprs doctor <bot> [connection]\n  mcprs tools <bot> [connection]\n  mcprs tool <bot> <connection> <tool>\n  mcprs song <bot> create --description TEXT [--wait] [--publish]\n  mcprs song <bot> create --lyrics @file --style STYLE --title TITLE [--publish]\n  mcprs song <bot> publish <id>... [--remix]\n  mcprs song <bot> show <id>\n  mcprs song <bot> edit <id> [--title T] [--lyrics @file] [--caption C]\n  mcprs connect test <bot>\n  mcprs tools <bot>\n  mcprs call <bot> <connection> <tool> '<json>' [--yes]\n  mcprs tools <bot> [connection]\n  mcprs tool <bot> <connection> <tool>\n  mcprs song <bot> create --description TEXT [--wait] [--publish]\n  mcprs song <bot> publish <id>... [--remix]\n  mcprs song <bot> show <id>\n  mcprs routine create <name> <bot> [--every <mins>]\n  mcprs routine step <routine> <connection> <tool> '<json>'\n  mcprs routine list\n  mcprs routine run <name> [--yes]\n  mcprs routine watch <name> <mins>\n  mcprs serve <bot>\n\n\
Env: GROK_CONNECT_HOME (state dir), GROK_KB_DIR (cofi notes), OLLAMA_HOST.\n\
Login: Suno and Replit use browser OAuth sign-in (no API key). The token is saved in oauth.json with mode 0600, never printed, and refreshes on its own. Token-env logins still work for other servers."
}

fn arg_after(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn serve(bot_name: &str) -> Result<(), String> {
    let bot = find_bot(bot_name)?;
    let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
    for conn in &bot.connections {
        if conn.kind == "stdio" {
            match mcp::StdioConn::spawn(&conn.name, &conn.command) {
                Ok(c) => {
                    println!("connected (held): {}", conn.name);
                    held.insert(conn.name.clone(), c);
                }
                Err(e) => println!("failed {}: {e}", conn.name),
            }
        } else {
            println!("ready: {} ({})", conn.name, conn.kind);
        }
    }
    println!("Holding {} connection(s) for bot {}. Commands: status | tools | call <conn> <tool> <json> | routine run <name> | quit", held.len(), bot.name);
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| format!("{e}"))?;
        let parts: Vec<&str> = line.trim().splitn(4, ' ').collect();
        match parts.first().copied().unwrap_or("") {
            "" => continue,
            "quit" | "exit" => break,
            "status" => { for (n, c) in held.iter_mut() { println!("{n}: alive={} ping={}", c.is_alive(), c.ping().is_ok()); } println!("connections held: {}", held.len()); }
            "tools" => { for conn in &bot.connections { match list_tools(&bot, conn) { Ok(t) => println!("{}: {}", conn.name, t), Err(e) => println!("{}: {e}", conn.name) } } }
            "call" if parts.len() >= 4 => {
                let args: serde_json::Value = serde_json::from_str(parts[3]).unwrap_or(serde_json::json!({}));
                let held_conn = held.get_mut(parts[1]);
                match call_tool(&bot, parts[1], parts[2], &args, held_conn) { Ok(o) => println!("{o}"), Err(e) => println!("error: {e}") }
            }
            "routine" if parts.get(1) == Some(&"run") && parts.len() >= 3 => {
                let routines: Vec<Routine> = load("routines.json");
                if let Some(r) = routines.iter().find(|r| r.name == parts[2]) {
                    match run_routine(r, &mut held) { Ok(log) => for l in log { println!("{l}"); }, Err(e) => println!("error: {e}") }
                } else { println!("no routine {}", parts[2]); }
            }
            _ => println!("unknown. Use: status | tools | call <conn> <tool> <json> | routine run <name> | quit"),
        }
        print!("> ");
        let _ = std::io::stdout().flush();
    }
    Ok(())
}

fn run_cli(args: &[String]) -> Result<String, String> {
    // Variable-length commands first.
    if args.first().map(|s| s.as_str()) == Some("serve") {
        let bot = args.get(1).ok_or("use: serve <bot>")?;
        serve(bot)?;
        return Ok("serve ended. Connections were closed.".into());
    }
    if args.first().map(|s| s.as_str()) == Some("connect")
        && args.get(1).map(|s| s.as_str()) == Some("add-stdio")
    {
        let (bot, name) = (
            args.get(2)
                .ok_or("use: connect add-stdio <bot> <name> -- <cmd...>")?,
            args.get(3).ok_or("missing name")?,
        );
        let dash = args
            .iter()
            .position(|x| x == "--")
            .ok_or("missing -- before the command")?;
        let command: Vec<String> = args[dash + 1..].to_vec();
        if command.is_empty() {
            return Err("empty command after --".into());
        }
        let env_names: Vec<String> = args
            .windows(2)
            .filter(|w| w[0] == "--env")
            .map(|w| w[1].split('=').next().unwrap_or(&w[1]).to_string())
            .collect();
        let mut list = bots();
        let b = list
            .iter_mut()
            .find(|b| &b.name == bot)
            .ok_or_else(|| format!("no bot {bot}"))?;
        b.connections.retain(|c| &c.name != name);
        b.connections.push(Conn {
            name: name.clone(),
            kind: "stdio".into(),
            command,
            url: None,
            token_env: None,
            auth: "none".into(),
            env_names,
            ..Default::default()
        });
        save("bots.json", &list)?;
        return Ok(format!(
            "Bot {bot} will connect to {name} over stdio and hold it in serve mode."
        ));
    }
    if args.first().map(|s| s.as_str()) == Some("connect")
        && args.get(1).map(|s| s.as_str()) == Some("add-http")
    {
        let (bot, name, url) = (
            args.get(2)
                .ok_or("use: connect add-http <bot> <name> <url>")?,
            args.get(3).ok_or("missing name")?,
            args.get(4).ok_or("missing url")?,
        );
        let mut list = bots();
        let b = list
            .iter_mut()
            .find(|b| &b.name == bot)
            .ok_or_else(|| format!("no bot {bot}"))?;
        b.connections.retain(|c| &c.name != name);
        b.connections.push(Conn {
            name: name.clone(),
            kind: "http".into(),
            command: vec![],
            url: Some(url.clone()),
            token_env: arg_after(args, "--token-env"),
            auth: "token".into(),
            client_id: arg_after(args, "--client-id").unwrap_or_default(),
            client_secret_env: arg_after(args, "--client-secret-env").unwrap_or_default(),
            ..Default::default()
        });
        save("bots.json", &list)?;
        return Ok(format!(
            "Bot {bot} will connect to {name} at {url}. Run login to hold its token."
        ));
    }
    if args.first().map(|s| s.as_str()) == Some("connect")
        && args.get(1).map(|s| s.as_str()) == Some("build")
    {
        let (bot, name, mcp_url) = (
            args.get(2)
                .ok_or("use: connect build <bot> <name> <mcp-url> [docs-url]")?,
            args.get(3).ok_or("missing site name")?,
            args.get(4).ok_or("missing mcp url")?,
        );
        let docs_url = args.get(5).map(|s| s.as_str()).unwrap_or("");
        let plan = analyze_site(mcp_url, docs_url);
        return save_site_confirmed(
            bot,
            name,
            mcp_url,
            docs_url,
            &plan,
            args.iter().any(|a| a == "--save-anyway"),
        );
    }
    if args.first().map(|s| s.as_str()) == Some("connect")
        && matches!(
            args.get(1).map(|s| s.as_str()),
            Some("add-suno") | Some("add-replit")
        )
    {
        let preset = args.get(1).unwrap().clone();
        let bot = args.get(2).ok_or("use: connect add-suno <bot>")?.clone();
        let (name, url) = if preset == "add-suno" {
            ("suno", "https://api.suno.com/mcp")
        } else {
            ("replit", "https://mcp.replit.com/server/mcp")
        };
        let mut list = bots();
        let b = list
            .iter_mut()
            .find(|b| b.name == bot)
            .ok_or_else(|| format!("no bot {bot}"))?;
        b.connections.retain(|c| c.name != name);
        b.connections.push(Conn {
            name: name.into(),
            kind: "http".into(),
            command: vec![],
            url: Some(url.into()),
            token_env: None,
            auth: "oauth".into(),
            ..Default::default()
        });
        save("bots.json", &list)?;
        return Ok(format!("Bot {bot} now has {name} at {url} (sign-in OAuth, no API key). Next: grok-connect-bot login {bot} {name}"));
    }
    if args.first().map(|s| s.as_str()) == Some("state") {
        let sub = args.get(1).map(|s| s.as_str()).unwrap_or("");
        match sub {
            "export" => {
                let path = args
                    .get(2)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home().join("exports").join("mcprs-state.zip"));
                let written = export_state_zip(&path)?;
                return Ok(format!(
                    "State exported → {} (bots/routines/tasks/settings/runs; OAuth tokens are never included).",
                    written.display()
                ));
            }
            "import" => {
                let path = args.get(2).ok_or("use: state import <zip-path>")?;
                return import_state_zip(std::path::Path::new(path));
            }
            _ => return Err("use: state export [path] | state import <path>".into()),
        }
    }
    if args.first().map(|s| s.as_str()) == Some("calendar") {
        // calendar export <bot> — write a subscribable .ics for this bot.
        let sub = args.get(1).map(|s| s.as_str()).unwrap_or("");
        if sub == "export" {
            let bot_name = args.get(2).ok_or("use: calendar export <bot>")?;
            let bot = find_bot(bot_name)?;
            let routines: Vec<Routine> = load("routines.json");
            let runs = engine::load_runs(&home());
            let ics = engine::render_ics(&bot, &routines, &runs, engine::now_local());
            let path = home().join(format!("mcprs-{bot_name}.ics"));
            std::fs::write(&path, &ics).map_err(|e| format!("{e}"))?;
            return Ok(format!(
                "Calendar written: {}\nImport it once: iOS (tap the .ics in Files/Mail → Add All), Android (Calendar app → Import), Windows Outlook (File → Open & Export → Import iCalendar). A live subscription URL served by the always-on daemon is the next step — see docs/PRESETS_AND_CALENDAR.md.",
                path.display()
            ));
        }
        if sub == "feed" {
            let what = args.get(2).map(|s| s.as_str()).unwrap_or("");
            let mut s = load_settings();
            match what {
                "on" => {
                    // Generate/persist the token FIRST, then reload so
                    // this save doesn't overwrite it with a stale snapshot.
                    let token = ensure_calendar_token();
                    let mut s = load_settings();
                    s.calendar_feed = true;
                    s.calendar_token = token;
                    save_settings(&s)?;
                    let _bot_name = args
                        .get(3)
                        .cloned()
                        .unwrap_or_else(|| s.default_bot.clone());
                    return Ok(format!(
                        "Calendar feed on (port {}). Restart the daemon to start serving — it binds at daemon startup. URL for a bot: mcprs calendar feed url <bot>",
                        s.calendar_port
                    ));
                }
                "off" => {
                    s.calendar_feed = false;
                    save_settings(&s)?;
                    return Ok(
                        "Calendar feed off. (Restart the daemon to stop the listener.)".into(),
                    );
                }
                "url" => {
                    let bot_name = args.get(3).ok_or("use: calendar feed url <bot>")?;
                    find_bot(bot_name)?;
                    return Ok(match calendar_feed_url(bot_name) {
                        Some(u) => format!("Subscribe this URL in your calendar app (LAN only, keep it secret — it is a capability link):\n{u}"),
                        None => "Feed is disabled or has no token. Enable: mcprs calendar feed on".into(),
                    });
                }
                _ => return Err("use: calendar feed on|off|url <bot>".into()),
            }
        }
        return Err("use: calendar export <bot> | calendar feed on|off|url <bot>".into());
    }
    if args.first().map(|s| s.as_str()) == Some("task") {
        let sub = args.get(1).map(|s| s.as_str()).unwrap_or("");
        match sub {
            "add" => {
                let bot = args.get(2).ok_or("use: task add <bot> \"<title>\" --kind email|report|info|doc|slides|sheet|note --prompt \"<instructions>\" [--research] [--due YYYY-MM-DD]")?;
                let title = args.get(3).ok_or("missing task title (quote it)")?;
                find_bot(bot)?;
                let task = crate::tasks::create_task(
                    bot,
                    title,
                    &arg_after(args, "--kind").unwrap_or_else(|| "note".into()),
                    &arg_after(args, "--prompt").unwrap_or_default(),
                    args.iter().any(|a| a == "--research"),
                    &arg_after(args, "--due").unwrap_or_default(),
                )?;
                return Ok(format!(
                    "Task {} created for bot {} ({}). Draft it: mcprs task do {}",
                    task.id, bot, task.kind, task.id
                ));
            }
            "list" => {
                let all = crate::tasks::load_tasks();
                let mine: Vec<&crate::tasks::Task> = match args.get(2) {
                    Some(b) => all.iter().filter(|t| &t.bot == b).collect(),
                    None => all.iter().collect(),
                };
                if mine.is_empty() {
                    return Ok("no tasks yet. Create one: mcprs task add <bot> \"title\" --kind email --prompt \"...\"".into());
                }
                return Ok(mine
                    .iter()
                    .map(|t| {
                        format!(
                            "{} [{}] {} — {} — {}",
                            t.id, t.kind, t.title, t.status, t.bot
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"));
            }
            "do" => {
                let id = args.get(2).ok_or("use: task do <task-id>")?;
                let task = crate::tasks::execute_task(id)?;
                return Ok(format!(
                    "Drafted {} ({}) [{status}]:\n{result}",
                    task.title,
                    task.id,
                    status = task.status,
                    result = task.result
                ));
            }
            "show" => {
                let id = args.get(2).ok_or("use: task show <task-id>")?;
                let all = crate::tasks::load_tasks();
                let task = all
                    .iter()
                    .find(|t| t.id == *id)
                    .ok_or_else(|| format!("no task {id}"))?;
                return Ok(if task.result.is_empty() {
                    format!(
                        "{} ({}) has no result yet — draft: mcprs task do {}",
                        task.title, task.status, task.id
                    )
                } else {
                    task.result.clone()
                });
            }
            "export" => {
                let id = args
                    .get(2)
                    .ok_or("use: task export <task-id> --format md|html|docx|pptx|xlsx|csv")?;
                let fmt = arg_after(args, "--format").unwrap_or_else(|| "md".into());
                let all = crate::tasks::load_tasks();
                let task = all
                    .iter()
                    .find(|t| t.id == *id)
                    .ok_or_else(|| format!("no task {id}"))?;
                let path = crate::tasks::export_task(task, &fmt)?;
                return Ok(format!("Exported {} → {}", task.title, path.display()));
            }
            "delete" => {
                let id = args.get(2).ok_or("use: task delete <task-id>")?;
                crate::tasks::delete_task(id)?;
                return Ok(format!("Task {id} deleted"));
            }
            _ => return Err("use: task add|list|do|show|export|delete ...".into()),
        }
    }
    if args.first().map(|s| s.as_str()) == Some("settings") {
        let sub = args.get(1).map(|s| s.as_str()).unwrap_or("show");
        let mut s = load_settings();
        match sub {
            "show" => {
                let cfg = provider_config();
                return Ok(format!(
                    "provider: {}\nmodel: {}\nsettings file: {}\n{}\nprecedence: settings.json wins over OLLAMA_HOST / GROK_ASK_MODEL env vars for provider fields (API keys always come from the environment)",
                    s.provider_kind,
                    cfg.model,
                    home().join("settings.json").display(),
                    cfg.describe()
                ));
            }
            "set-model" => {
                s.model = args
                    .get(2)
                    .cloned()
                    .ok_or("use: settings set-model <model>")?;
                s.version = 2;
                save_settings(&s)?;
                // validate against catalog when ollama
                let cfg = provider_config();
                return Ok(format!(
                    "model set to {} (effective: {})",
                    s.model, cfg.model
                ));
            }
            "set-provider" => {
                let kind = args
                    .get(2)
                    .cloned()
                    .ok_or("use: settings set-provider ollama <host> | openai-compat <base-url>")?;
                let target = args.get(3).cloned().unwrap_or_default();
                s.provider_kind = kind.clone();
                if kind == "ollama" {
                    if !target.is_empty() {
                        s.provider_host = target;
                    }
                } else if !target.is_empty() {
                    s.provider_base_url = target;
                }
                if let Some(k) = arg_after(args, "--key-env") {
                    s.api_key_env = k;
                }
                s.version = 2;
                save_settings(&s)?;
                return Ok(format!("provider set: {}", provider_config().describe()));
            }
            "set-default-bot" => {
                let b = args
                    .get(2)
                    .cloned()
                    .ok_or("use: settings set-default-bot <bot>")?;
                find_bot(&b)?;
                s.default_bot = b;
                s.version = 2;
                save_settings(&s)?;
                return Ok("default bot set".into());
            }
            _ => return Err(
                "use: settings show|set-model <m>|set-provider <kind> <url>|set-default-bot <bot>"
                    .into(),
            ),
        }
    }
    if args.first().map(|s| s.as_str()) == Some("models")
        || (args.first().map(|s| s.as_str()) == Some("model")
            && args.get(1).map(|s| s.as_str()) == Some("list"))
    {
        let cfg = provider_config();
        if cfg.kind != cofi::provider::ProviderKind::Ollama {
            return Ok(format!(
                "provider is hosted: model={} base={} (catalog is Ollama-only)",
                cfg.model, cfg.base_url
            ));
        }
        let models = cofi::provider::fetch_ollama_models(&cfg.host)?;
        if models.is_empty() {
            return Ok(format!(
                "no models at {}. Pull one: ollama pull llama3.2",
                cfg.host
            ));
        }
        let picked = cofi::provider::pick_chat_model(&models, &cfg.model);
        let mut out = format!("Ollama at {} — effective model: {}\n", cfg.host, cfg.model);
        for m in &models {
            let mark = if Some(&m.name) == picked.as_ref() {
                " <- chat default"
            } else if m.is_embedding() {
                " (embedding)"
            } else {
                ""
            };
            let size_part = if m.size_label().is_empty() {
                String::new()
            } else {
                format!(" ({})", m.size_label())
            };
            out.push_str(&format!("{}{size_part}{mark}\n", m.name));
        }
        return Ok(out);
    }
    if args.first().map(|s| s.as_str()) == Some("bot")
        && args.get(1).map(|s| s.as_str()) == Some("package")
    {
        let bot_name = args.get(2).ok_or("use: bot package <bot> [--name Display] [--color #RRGGBB] [--icon X] [--tagline T] [--focus F] [--add-topic T] [--pause|--resume]")?;
        let mut list = bots();
        let b = list
            .iter_mut()
            .find(|b| &b.name == bot_name)
            .ok_or_else(|| format!("no bot {bot_name}"))?;
        if let Some(v) = arg_after(args, "--name") {
            b.display_name = v;
        }
        if let Some(v) = arg_after(args, "--color") {
            b.color = v;
        }
        if let Some(v) = arg_after(args, "--icon") {
            b.icon = v;
        }
        if let Some(v) = arg_after(args, "--tagline") {
            b.tagline = v;
        }
        if let Some(v) = arg_after(args, "--focus") {
            b.daily_focus = v;
        }
        if args.iter().any(|x| x == "--clear-topics") {
            b.topics.clear();
        }
        for w in args.windows(2) {
            if w[0] == "--add-topic" && !b.topics.contains(&w[1]) {
                b.topics.push(w[1].clone());
            }
        }
        if args.iter().any(|x| x == "--pause") {
            b.enabled = false;
        }
        if args.iter().any(|x| x == "--resume") {
            b.enabled = true;
        }
        let summary = format!(
            "{} {} ({}) color={} icon={} tagline={} focus={} topics={:?} enabled={}",
            b.glyph(),
            b.title(),
            b.name,
            bot_color_hex(b),
            b.glyph(),
            b.tagline,
            b.daily_focus,
            b.topics,
            b.enabled
        );
        save("bots.json", &list)?;
        return Ok(format!("bot package saved: {summary}"));
    }
    if args.first().map(|s| s.as_str()) == Some("connect")
        && args.get(1).map(|s| s.as_str()) == Some("remove")
    {
        let bot_name = args
            .get(2)
            .ok_or("use: connect remove <bot> <connection>")?;
        let conn_name = args.get(3).ok_or("missing connection name")?;
        let mut list = bots();
        let b = list
            .iter_mut()
            .find(|b| &b.name == bot_name)
            .ok_or_else(|| format!("no bot {bot_name}"))?;
        let before = b.connections.len();
        b.connections.retain(|c| &c.name != conn_name);
        if b.connections.len() == before {
            return Err(format!("bot {bot_name} has no connection {conn_name}"));
        }
        save("bots.json", &list)?;
        return Ok(format!(
            "Removed connection {conn_name} from bot {bot_name}."
        ));
    }
    if args.first().map(|s| s.as_str()) == Some("connect")
        && args.get(1).map(|s| s.as_str()) == Some("presets")
    {
        let mut out = String::from("Popular MCP presets — add with: connect add-<id> <bot>\n");
        for p in crate::presets::PRESETS {
            out.push_str(&crate::presets::describe(p));
            out.push('\n');
        }
        return Ok(out);
    }
    if args.first().map(|s| s.as_str()) == Some("connect")
        && args
            .get(1)
            .map(|s| s.as_str())
            .map(|s| s.starts_with("add-") && s.len() > 4)
            .unwrap_or(false)
    {
        let preset_id = args.get(1).unwrap()[4..].to_string();
        if crate::presets::find(&preset_id).is_some() {
            let bot = args
                .get(2)
                .ok_or("use: connect add-<preset> <bot>  (see: connect presets)")?
                .clone();
            return crate::presets::add_preset(&bot, &preset_id);
        }
    }
    if args.first().map(|s| s.as_str()) == Some("connect")
        && args.get(1).map(|s| s.as_str()) == Some("cache")
    {
        let bot_name = args.get(2).ok_or("use: connect cache <bot> [connection]")?;
        let bot = find_bot(bot_name)?;
        let only = args.get(3).map(|s| s.as_str());
        let mut out = Vec::new();
        for conn in &bot.connections {
            if let Some(o) = only {
                if conn.name != o {
                    continue;
                }
            }
            match refresh_tool_cache(bot_name, &conn.name) {
                Ok(n) => out.push(format!("{}: cached {n} tool(s)", conn.name)),
                Err(e) => out.push(format!("{}: FAILED {e}", conn.name)),
            }
        }
        if out.is_empty() {
            out.push("no connections to cache".into());
        }
        return Ok(out.join("\n"));
    }
    if args.first().map(|s| s.as_str()) == Some("doctor") {
        let bot_name = args.get(1).ok_or("use: doctor <bot> [connection]")?;
        let bot = find_bot(bot_name)?;
        let only = args.get(2).map(|s| s.as_str());
        let mut out = Vec::new();
        out.push(format!(
            "bot {bot_name}: {} connection(s)",
            bot.connections.len()
        ));
        for conn in &bot.connections {
            if let Some(o) = only {
                if conn.name != o {
                    continue;
                }
            }
            out.push(format!(
                "[{}] kind={} auth={} url={}",
                conn.name,
                conn.kind,
                if conn.auth.is_empty() {
                    "none"
                } else {
                    &conn.auth
                },
                conn.url.as_deref().unwrap_or("-")
            ));
            if conn.auth == "oauth" {
                out.push(format!(
                    "  {}",
                    oauth::token_info(&home(), bot_name, &conn.name)
                ));
                out.push(format!(
                    "  token stored: {}",
                    oauth::storage_status(&home(), bot_name, &conn.name)
                ));
            } else if conn.token_env.is_some() {
                out.push(format!(
                    "  token env {}: {}",
                    conn.token_env.as_deref().unwrap_or(""),
                    held_token(&bot, conn).is_some()
                ));
            }
            if let Some(cache) = &conn.tool_cache {
                out.push(format!(
                    "  cache: {} tool(s) · {}",
                    cache.tools.len(),
                    tool_cache_age_note(&cache.fetched_at)
                ));
            }
            match list_tools(&bot, conn) {
                Ok(tools) => {
                    let names: Vec<String> = tools
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|t| {
                                    t.get("name")
                                        .and_then(|n| n.as_str())
                                        .map(|s| s.to_string())
                                })
                                .take(8)
                                .collect()
                        })
                        .unwrap_or_default();
                    out.push(format!(
                        "  tools: ok, {} found. first: {}",
                        tools.as_array().map(|a| a.len()).unwrap_or(0),
                        names.join(", ")
                    ));
                }
                Err(e) => out.push(format!("  tools: FAILED - {e}")),
            }
        }
        return Ok(out.join("\n"));
    }
    if args.first().map(|s| s.as_str()) == Some("song") {
        return song_command(args);
    }
    if args.first().map(|s| s.as_str()) == Some("tool") {
        let (bot_name, conn_name, tool_name) = (
            args.get(1).ok_or("use: tool <bot> <connection> <tool>")?,
            args.get(2).ok_or("missing connection")?,
            args.get(3).ok_or("missing tool")?,
        );
        let bot = find_bot(bot_name)?;
        let conn = bot
            .connections
            .iter()
            .find(|c| &c.name == conn_name)
            .ok_or("no such connection")?;
        let tools = list_tools(&bot, conn)?;
        let found = tools.as_array().and_then(|a| {
            a.iter()
                .find(|x| x.get("name").and_then(|n| n.as_str()) == Some(tool_name.as_str()))
        });
        return match found {
            Some(v) => Ok(serde_json::to_string_pretty(v).unwrap_or_default()),
            None => Err(format!("no tool {tool_name} on {conn_name}")),
        };
    }
    if args.first().map(|s| s.as_str()) == Some("ask") {
        let bot = args.get(1).ok_or("use: ask <bot> \"<task>\" [--yes]")?;
        let task = args.get(2).ok_or("missing task in quotes")?;
        let yes = args.iter().any(|x| x == "--yes");
        return ask_bot(bot, task, yes);
    }
    if args.first().map(|s| s.as_str()) == Some("daemon")
        && matches!(
            args.get(1).map(|s| s.as_str()),
            Some("install") | Some("status") | Some("uninstall")
        )
    {
        let action = args.get(1).unwrap().as_str();
        let bot = args
            .get(2)
            .ok_or("use: daemon install|status|uninstall <bot>")?;
        return match action {
            "install" => daemon_install(bot),
            "status" => Ok(daemon_status(bot)),
            _ => Ok(daemon_uninstall(bot)),
        };
    }
    if args.first().map(|s| s.as_str()) == Some("daemon") {
        let bot = args
            .get(1)
            .ok_or("use: daemon <bot> [--ticks N] [--tick-secs S]")?;
        let ticks = arg_after(args, "--ticks").and_then(|v| v.parse::<u64>().ok());
        let tick_secs = arg_after(args, "--tick-secs")
            .and_then(|v| v.parse::<u64>().ok())
            .or_else(|| {
                std::env::var("GROK_DAEMON_TICK_SECS")
                    .ok()
                    .and_then(|v| v.parse().ok())
            })
            .unwrap_or(30);
        return daemon(bot, ticks, tick_secs);
    }
    if args.first().map(|s| s.as_str()) == Some("login") {
        let (bot, conn_name) = (
            args.get(1)
                .ok_or("use: login <bot> <connection> [--token-env VAR]")?,
            args.get(2).ok_or("missing connection")?,
        );
        // OAuth connections (Suno, Replit) log in with a browser sign-in, no token env.
        {
            let b0 = find_bot(bot)?;
            if let Some(c0) = b0.connections.iter().find(|c| &c.name == conn_name) {
                if c0.auth == "oauth" && !args.iter().any(|x| x == "--token-env") {
                    let url = c0.url.clone().ok_or("oauth connection has no url")?;
                    let cid = arg_after(args, "--client-id").or_else(|| {
                        if c0.client_id.is_empty() {
                            None
                        } else {
                            Some(c0.client_id.clone())
                        }
                    });
                    if let Some(secret_env) = arg_after(args, "--client-secret-env") {
                        let mut list = bots();
                        if let Some(b) = list.iter_mut().find(|b| &b.name == bot) {
                            if let Some(c) = b.connections.iter_mut().find(|c| &c.name == conn_name)
                            {
                                c.client_secret_env = secret_env;
                            }
                        }
                        let _ = save("bots.json", &list);
                    }
                    let secret_env = arg_after(args, "--client-secret-env").or_else(|| {
                        if c0.client_secret_env.is_empty() {
                            None
                        } else {
                            Some(c0.client_secret_env.clone())
                        }
                    });
                    return oauth::login_full(
                        &home(),
                        bot,
                        conn_name,
                        &url,
                        cid.as_deref(),
                        secret_env.as_deref(),
                    );
                }
            }
        }
        let var = arg_after(args, "--token-env").ok_or(
            "give --token-env VAR. Put the real token in that env var, not on the command line.",
        )?;
        let held = std::env::var(&var)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        let mut list = bots();
        let b = list
            .iter_mut()
            .find(|b| &b.name == bot)
            .ok_or_else(|| format!("no bot {bot}"))?;
        let c = b
            .connections
            .iter_mut()
            .find(|c| &c.name == conn_name)
            .ok_or_else(|| format!("no connection {conn_name}"))?;
        c.token_env = Some(var.clone());
        save("bots.json", &list)?;
        return Ok(if held {
            format!("Login held for {bot}/{conn_name}: token found in {var} (value not shown, not saved). It will be held in memory in serve mode.")
        } else {
            format!("Saved token source {var} for {bot}/{conn_name}, but {var} is empty right now. Set it, then run serve.")
        });
    }
    if args.first().map(|s| s.as_str()) == Some("call") {
        let (bot_name, conn_name, tool) = (
            args.get(1)
                .ok_or("use: call <bot> <conn> <tool> '<json>' [--yes]")?,
            args.get(2).ok_or("missing connection")?,
            args.get(3).ok_or("missing tool")?,
        );
        let json = args.get(4).map(|s| s.as_str()).unwrap_or("{}");
        if !args.iter().any(|x| x == "--yes") {
            return Ok(format!(
                "Preview only. Would call {conn_name}.{tool} with {json}. Add --yes to run it."
            ));
        }
        let bot = find_bot(bot_name)?;
        let args_v: serde_json::Value = json_arg(json)?;
        let mut empty: HashMap<String, mcp::StdioConn> = HashMap::new();
        let _ = &mut empty;
        return call_tool(&bot, conn_name, tool, &args_v, None);
    }
    if args.first().map(|s| s.as_str()) == Some("routine")
        && matches!(
            args.get(1).map(|s| s.as_str()),
            Some("schedule")
                | Some("enable")
                | Some("disable")
                | Some("approve")
                | Some("llm-step")
                | Some("dry-run")
                | Some("clone")
        )
    {
        let action = args.get(1).unwrap().clone();
        let name = args
            .get(2)
            .ok_or("use: routine schedule|enable|disable|approve|llm-step|dry-run <name> ...")?
            .clone();
        let mut list: Vec<Routine> = load("routines.json");
        let mut cloned_routine: Option<Routine> = None;
        let clone_target_exists = args
            .get(3)
            .map(|n| list.iter().any(|x| &x.name == n))
            .unwrap_or(false);
        let r = list
            .iter_mut()
            .find(|r| r.name == name)
            .ok_or_else(|| format!("no routine {name}"))?;
        match action.as_str() {
            "enable" => {
                r.enabled = true;
            }
            "disable" => {
                r.enabled = false;
            }
            "approve" => {
                crate::engine::approve(r);
            }
            "schedule" => {
                let kind = args.get(3).cloned().ok_or("use: routine schedule <name> daily HH:MM | weekly 1,3 09:00 | interval <mins> | cron \"0 9 * * *\"")?;
                let mut sch = Schedule {
                    kind: kind.clone(),
                    misfire: "run_once".into(),
                    ..Default::default()
                };
                match kind.as_str() {
                    "daily" => {
                        sch.at = args.get(4).cloned().ok_or("daily needs HH:MM")?;
                    }
                    "weekly" => {
                        let days = args
                            .get(4)
                            .cloned()
                            .ok_or("weekly needs weekdays like 1,3 (0=Mon)")?;
                        sch.weekdays = days
                            .split(',')
                            .filter_map(|d| d.trim().parse::<u64>().ok())
                            .collect();
                        sch.at = args.get(5).cloned().ok_or("weekly needs HH:MM")?;
                    }
                    "interval" => {
                        sch.every_mins = args.get(4).and_then(|v| v.parse().ok());
                    }
                    "cron" => {
                        // Cron may arrive as one quoted arg or five bare args.
                        let joined = args[4..]
                            .iter()
                            .filter(|a| !a.starts_with("--"))
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(" ");
                        sch.expr = joined;
                        if engine::next_cron(&sch.expr, engine::now_local()).is_none() {
                            return Err(format!("cron expression {:?} never matches in the next 8 days (or is invalid)", sch.expr));
                        }
                    }
                    _ => return Err("schedule kind: daily|weekly|interval|cron".into()),
                }
                r.schedule = Some(sch);
                engine::mark_edited(r);
            }
            "llm-step" => {
                let id = args.get(3).cloned().ok_or("use: routine llm-step <name> <id> \"<prompt template>\" [--output-as x] [--model y]")?;
                let prompt = args
                    .get(4)
                    .cloned()
                    .ok_or("missing prompt template (quote it)")?;
                r.steps.push(Step {
                    id: id.clone(),
                    kind: "llm".into(),
                    prompt,
                    output_as: arg_after(args, "--output-as").unwrap_or(id),
                    model: arg_after(args, "--model").unwrap_or_default(),
                    ..Default::default()
                });
                engine::mark_edited(r);
            }
            "clone" => {
                let new_name = args
                    .get(3)
                    .cloned()
                    .ok_or("use: routine clone <name> <new-name>")?;
                if clone_target_exists {
                    return Err(format!("routine {new_name} already exists"));
                }
                let mut copy = r.clone();
                copy.name = new_name;
                copy.approval_state = "needs_review".to_string();
                copy.approval_hash = String::new();
                cloned_routine = Some(copy);
            }
            "dry-run" => {
                save("routines.json", &list)?;
                let found = list.iter().find(|x| x.name == name).cloned();
                if let Some(rr) = found {
                    let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
                    return run_routine_mode(&rr, &mut held, engine::RunMode::DryRun)
                        .map(|log| log.join("\n"));
                }
                return Err("unreachable".into());
            }
            _ => unreachable!(),
        }
        if let Some(copy) = cloned_routine.take() {
            let new_name = copy.name.clone();
            list.push(copy);
            save("routines.json", &list)?;
            return Ok(format!(
                "Cloned {name} → {new_name} (needs review before the daemon runs it unattended)"
            ));
        }
        let msg = format!(
            "routine {name}: {} schedule={} approval={} enabled={}",
            action,
            engine::describe_schedule(r),
            r.approval_state,
            r.enabled
        );
        save("routines.json", &list)?;
        return Ok(msg);
    }
    if args.first().map(|s| s.as_str()) == Some("routine")
        && args.get(1).map(|s| s.as_str()) == Some("create")
    {
        let (name, bot) = (
            args.get(2)
                .ok_or("use: routine create <name> <bot> [--every <mins>]")?,
            args.get(3).ok_or("missing bot")?,
        );
        find_bot(bot)?;
        let every = arg_after(args, "--every").and_then(|v| v.parse::<u64>().ok());
        let mut list: Vec<Routine> = load("routines.json");
        list.retain(|r| &r.name != name);
        list.push(Routine {
            name: name.clone(),
            bot: bot.clone(),
            every_mins: every,
            steps: vec![],
            approval_state: "needs_review".to_string(),
            ..Default::default()
        });
        save("routines.json", &list)?;
        return Ok(format!("Created routine {name} for bot {bot}. Add steps with: routine step {name} <connection> <tool> '<json>'"));
    }
    if args.first().map(|s| s.as_str()) == Some("routine")
        && args.get(1).map(|s| s.as_str()) == Some("step")
    {
        let (name, conn, tool, json) = (
            args.get(2)
                .ok_or("use: routine step <routine> <conn> <tool> '<json>'")?,
            args.get(3).ok_or("missing conn")?,
            args.get(4).ok_or("missing tool")?,
            args.get(5).ok_or("missing json")?,
        );
        let mut list: Vec<Routine> = load("routines.json");
        let r = list
            .iter_mut()
            .find(|r| &r.name == name)
            .ok_or_else(|| format!("no routine {name}"))?;
        let args_v: serde_json::Value = json_arg(json)?;
        r.steps.push(Step::tool_step(conn, tool, args_v));
        r.approval_state = "needs_review".to_string();
        let n = r.steps.len();
        save("routines.json", &list)?;
        return Ok(format!("Routine {name} now has {n} step(s)."));
    }
    if args.first().map(|s| s.as_str()) == Some("routine")
        && args.get(1).map(|s| s.as_str()) == Some("run")
    {
        let name = args.get(2).ok_or("use: routine run <name> [--yes]")?;
        if !args.iter().any(|x| x == "--yes") {
            return Ok(format!(
                "Preview only. Would run routine {name}. Add --yes to run it."
            ));
        }
        let list: Vec<Routine> = load("routines.json");
        let r = list
            .iter()
            .find(|r| &r.name == name)
            .ok_or_else(|| format!("no routine {name}"))?;
        let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
        return run_routine(r, &mut held).map(|log| log.join("\n"));
    }
    if args.first().map(|s| s.as_str()) == Some("routine")
        && args.get(1).map(|s| s.as_str()) == Some("watch")
    {
        let (name, mins) = (
            args.get(2).ok_or("use: routine watch <name> <mins>")?,
            args.get(3)
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(60),
        );
        let list: Vec<Routine> = load("routines.json");
        let r = list
            .iter()
            .find(|r| &r.name == name)
            .ok_or_else(|| format!("no routine {name}"))?
            .clone();
        println!("Watching routine {name} every {mins} min. Press Ctrl+C to stop.");
        loop {
            let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
            match run_routine(&r, &mut held) {
                Ok(log) => {
                    for l in log {
                        println!("{l}");
                    }
                }
                Err(e) => println!("error: {e}"),
            }
            std::thread::sleep(std::time::Duration::from_secs(mins * 60));
        }
    }
    let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    match a.as_slice() {
        ["--check"] => {
            let mut out = format!(
                "MCPrs ok\nstate={}\nkb={}\nbots={}\n",
                home().display(),
                cofi::kb_dir().display(),
                bots().len()
            );
            out.push_str(&format!(
                "cofi_tools={}\n",
                cofi::tool_defs().as_array().map(|v| v.len()).unwrap_or(0)
            ));
            Ok(out)
        }
        ["--help"] | ["-h"] => Ok(usage().to_string()),
        ["bot", "list"] => {
            let list = bots();
            if list.is_empty() {
                return Ok("no bots yet. Create one: grok-connect-bot bot create mybot".into());
            }
            Ok(list
                .iter()
                .map(|b| format!("{} — {} connection(s)", b.name, b.connections.len()))
                .collect::<Vec<_>>()
                .join("\n"))
        }
        ["bot", "export", name, ..] => {
            let bot = find_bot(name)?;
            let routines: Vec<Routine> = load::<Vec<Routine>>("routines.json")
                .into_iter()
                .filter(|r| &r.bot == name)
                .collect();
            let default_path = home().join("exports").join(format!("{name}.json"));
            let path = args.get(3).map(PathBuf::from).unwrap_or(default_path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("{e}"))?;
            }
            let bundle = serde_json::json!({
                "mcprs_export_version": 1,
                "bot": bot,
                "routines": routines,
            });
            std::fs::write(
                &path,
                serde_json::to_string_pretty(&bundle).unwrap_or_default(),
            )
            .map_err(|e| format!("{e}"))?;
            Ok(format!(
                "Bot {name} exported ({} connection(s), {} routine(s)) → {}. Import anywhere with: mcprs bot import {}",
                bot.connections.len(),
                bundle["routines"].as_array().map(|a| a.len()).unwrap_or(0),
                path.display(),
                path.display()
            ))
        }
        ["bot", "import", path_str, ..] => {
            let text = std::fs::read_to_string(path_str)
                .map_err(|e| format!("cannot read {path_str}: {e}"))?;
            let value: serde_json::Value =
                serde_json::from_str(&text).map_err(|e| format!("not a bot export: {e}"))?;
            // Bundle format {bot, routines} or legacy bare Bot.
            let (mut imported, imported_routines): (Bot, Vec<Routine>) =
                if let Some(bot_v) = value.get("bot") {
                    let b: Bot = serde_json::from_value(bot_v.clone())
                        .map_err(|e| format!("exported bot is invalid: {e}"))?;
                    let rs: Vec<Routine> = value
                        .get("routines")
                        .and_then(|r| serde_json::from_value(r.clone()).ok())
                        .unwrap_or_default();
                    (b, rs)
                } else {
                    let b: Bot = serde_json::from_value(value.clone())
                        .map_err(|e| format!("not a bot export: {e}"))?;
                    (b, vec![])
                };
            if imported.name.is_empty() || imported.name.contains(char::is_whitespace) {
                return Err("imported bot has no valid name".into());
            }
            let mut list = bots();
            let base = imported.name.clone();
            let mut n = 2;
            while list.iter().any(|b| b.name == imported.name) {
                imported.name = format!("{base}-{n}");
                n += 1;
            }
            let final_name = imported.name.clone();
            list.push(imported);
            save("bots.json", &list)?;
            let mut all_routines: Vec<Routine> = load("routines.json");
            let mut imported_count = 0;
            for mut r in imported_routines {
                r.bot = final_name.clone();
                r.approval_state = "needs_review".to_string();
                r.approval_hash = String::new();
                let rbase = r.name.clone();
                let mut rn = 2;
                while all_routines.iter().any(|x| x.name == r.name) {
                    r.name = format!("{rbase}-{rn}");
                    rn += 1;
                }
                all_routines.push(r);
                imported_count += 1;
            }
            if imported_count > 0 {
                save("routines.json", &all_routines)?;
            }
            Ok(format!(
                "Imported bot as {final_name} with {imported_count} routine(s) (imported routines need review before the daemon runs them). Next: mcprs connect cache {final_name}, then sign in where needed: mcprs login {final_name} <connection>"
            ))
        }
        ["bot", "delete", name, ..] => {
            let mut list = bots();
            if !list.iter().any(|b| &b.name == name) {
                return Err(format!("no bot named {name}"));
            }
            list.retain(|b| &b.name != name);
            save("bots.json", &list)?;
            let mut routines: Vec<Routine> = load("routines.json");
            let before = routines.len();
            routines.retain(|r| &r.bot != name);
            let removed_routines = before - routines.len();
            if removed_routines > 0 {
                save("routines.json", &routines)?;
            }
            Ok(format!(
                "Deleted bot {name} and {removed_routines} routine(s) that belonged to it."
            ))
        }
        ["bot", "create", name, ..] => {
            let mut list = bots();
            if list.iter().any(|b| &b.name == name) {
                return Err(format!("bot {name} already exists"));
            }
            let prompt = arg_after(args, "--prompt").unwrap_or_default();
            list.push(Bot {
                name: name.to_string(),
                prompt,
                connections: vec![],
                ..Default::default()
            });
            save("bots.json", &list)?;
            Ok(format!(
                "Created bot {name}. Next: grok-connect-bot connect add-cofi {name}"
            ))
        }
        ["connect", "add-cofi", bot] => {
            let mut list = bots();
            let b = list
                .iter_mut()
                .find(|b| &b.name == bot)
                .ok_or_else(|| format!("no bot {bot}"))?;
            if !b.connections.iter().any(|c| c.name == "cofi") {
                b.connections.push(Conn {
                    name: "cofi".into(),
                    kind: "cofi".into(),
                    command: vec![],
                    url: None,
                    token_env: None,
                    auth: "none".into(),
                    ..Default::default()
                });
            }
            save("bots.json", &list)?;
            Ok(format!(
                "Bot {bot} now has the built-in cofi connection (Rust, no Python)."
            ))
        }
        ["connect", "test", bot] => {
            let b = find_bot(bot)?;
            let mut out = Vec::new();
            for conn in &b.connections {
                match list_tools(&b, conn) {
                    Ok(t) => out.push(format!(
                        "{}: ok, {} tool(s)",
                        conn.name,
                        t.as_array().map(|v| v.len()).unwrap_or(0)
                    )),
                    Err(e) => out.push(format!("{}: FAILED — {e}", conn.name)),
                }
            }
            if out.is_empty() {
                out.push("no connections yet".into());
            }
            Ok(out.join("\n"))
        }
        ["tools", bot] => {
            let b = find_bot(bot)?;
            let mut out = Vec::new();
            for conn in &b.connections {
                match list_tools(&b, conn) {
                    Ok(t) => out.push(format!(
                        "{}:\n{}",
                        conn.name,
                        serde_json::to_string_pretty(&t).unwrap_or_default()
                    )),
                    Err(e) => out.push(format!("{}: {e}", conn.name)),
                }
            }
            Ok(out.join("\n"))
        }
        ["tools", bot, conn_name] => {
            let b = find_bot(bot)?;
            let conn = b
                .connections
                .iter()
                .find(|c| &c.name == conn_name)
                .ok_or("no such connection")?;
            match list_tools(&b, conn) {
                Ok(t) => Ok(t
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.get("name").and_then(|n| n.as_str()))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()),
                Err(e) => Err(e),
            }
        }
        ["routine", "list"] => {
            let list: Vec<Routine> = load("routines.json");
            if list.is_empty() {
                return Ok("no routines yet".into());
            }
            Ok(list
                .iter()
                .map(|r| {
                    format!(
                        "{} — bot {} — {} step(s) — {} — {} — {}",
                        r.name,
                        r.bot,
                        r.steps.len(),
                        engine::describe_schedule(r),
                        if r.enabled { "enabled" } else { "disabled" },
                        if crate::routine_approved(r) {
                            "approved"
                        } else {
                            "needs review"
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        _ => Err(format!("unknown command.\n{}", usage())),
    }
}

pub fn main_entry() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // No command opens MCPrs (the GUI), like a normal app.
    // CLI commands still work for setup and scripts.
    if args.is_empty() || args[0] == "app" || args[0] == "gui" || args[0] == "tui" {
        // `tui` is kept as an alias for muscle memory; the terminal
        // screen itself was removed in 1.0 (GUI parity — see README).
        let bot = args
            .get(1)
            .cloned()
            .or_else(|| {
                let d = load_settings().default_bot;
                if d.is_empty() {
                    None
                } else {
                    Some(d)
                }
            })
            .filter(|s| !s.is_empty())
            .or_else(|| bots().first().map(|b| b.name.clone()));
        if let Err(e) = gui::run(bot) {
            eprintln!("MCPrs GUI failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    match run_cli(&args) {
        Ok(out) => println!("{out}"),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Legacy CLI tests share the process-global GROK_CONNECT_HOME env
    // var; serialize them so `cargo test` passes in parallel too.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn env_guard() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn test_home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gcb-connect-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("GROK_CONNECT_HOME", &dir);
        std::env::set_var("GROK_KB_DIR", &dir);
        std::fs::write(dir.join("note.md"), "# Note\n\nThe secret word is marmalade and reuse matters here.\n\nMore text about reuse and routines.").unwrap_or(());
        dir
    }
    #[test]
    fn kb_dir_falls_back_to_state_home_knowledge() {
        let _guard = env_guard();
        let saved: Vec<(&str, Option<String>)> =
            ["GROK_KB_DIR", "GROK_CONNECT_HOME", "HOME", "USERPROFILE"]
                .iter()
                .map(|k| (*k, std::env::var(k).ok()))
                .collect();
        let base = std::env::temp_dir().join(format!("gcb-kb-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let fake_home = base.join("home");
        let state_home = base.join("state");
        std::fs::create_dir_all(state_home.join("knowledge")).unwrap();
        std::fs::write(state_home.join("knowledge/note.md"), "# Note\nseeded kb\n").unwrap();
        std::env::set_var("GROK_KB_DIR", "");
        std::env::set_var("HOME", &fake_home);
        std::env::set_var("USERPROFILE", &fake_home);
        std::env::set_var("GROK_CONNECT_HOME", &state_home);
        assert_eq!(cofi::kb_dir(), state_home.join("knowledge"));
        for (k, v) in saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn bot_connect_routine_flow() {
        let _guard = env_guard();
        let dir = std::env::temp_dir().join(format!("gcb-connect-flow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("GROK_CONNECT_HOME", &dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("GROK_KB_DIR", &dir);
        std::fs::write(dir.join("note.md"), "# Note\n\nThe secret word is marmalade and reuse matters here.\n\nMore text about reuse and routines for the bot.").unwrap();
        assert!(run_cli(&["bot".into(), "create".into(), "demo".into()]).is_ok());
        assert!(run_cli(&["connect".into(), "add-cofi".into(), "demo".into()]).is_ok());
        let tools = run_cli(&["tools".into(), "demo".into()]).unwrap();
        assert!(tools.contains("kb_search"));
        let out = run_cli(&[
            "call".into(),
            "demo".into(),
            "cofi".into(),
            "kb_search".into(),
            "{\"query\":\"marmalade\"}".into(),
            "--yes".into(),
        ])
        .unwrap();
        assert!(out.contains("marmalade"));
        assert!(run_cli(&[
            "routine".into(),
            "create".into(),
            "daily".into(),
            "demo".into()
        ])
        .is_ok());
        assert!(run_cli(&[
            "routine".into(),
            "step".into(),
            "daily".into(),
            "cofi".into(),
            "kb_list".into(),
            "{}".into()
        ])
        .is_ok());
        let log = run_cli(&[
            "routine".into(),
            "run".into(),
            "daily".into(),
            "--yes".into(),
        ])
        .unwrap();
        assert!(log.contains("kb_list"));
        let _ = test_home("cleanup");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn ask_plan_daemon_and_presets() {
        let _guard = env_guard();
        let plan = parse_plan("noise {\"calls\":[{\"connection\":\"cofi\",\"tool\":\"kb_list\",\"arguments\":{}}]} end").unwrap();
        assert_eq!(plan["calls"].as_array().unwrap().len(), 1);
        assert!(parse_plan("no json here").is_none());
        let bare = parse_plan("[{\"connection\":\"cofi\",\"tool\":\"kb_list\",\"arguments\":{}}]")
            .unwrap();
        assert_eq!(bare["calls"].as_array().unwrap().len(), 1);
        let (verifier, challenge) = oauth::pkce_pair();
        assert!(verifier.len() > 20 && challenge.len() > 20 && verifier != challenge);
        // Presets land with OAuth auth and the verified service URLs.
        let dir = std::env::temp_dir().join(format!("gcb-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("GROK_CONNECT_HOME", &dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("GROK_KB_DIR", &dir);
        assert!(run_cli(&["bot".into(), "create".into(), "svc".into()]).is_ok());
        assert!(run_cli(&["connect".into(), "add-suno".into(), "svc".into()]).is_ok());
        assert!(run_cli(&["connect".into(), "add-replit".into(), "svc".into()]).is_ok());
        let bot = find_bot("svc").unwrap();
        let suno = bot.connections.iter().find(|c| c.name == "suno").unwrap();
        assert_eq!(suno.url.as_deref(), Some("https://api.suno.com/mcp"));
        assert_eq!(suno.auth, "oauth");
        let replit = bot.connections.iter().find(|c| c.name == "replit").unwrap();
        assert_eq!(
            replit.url.as_deref(),
            Some("https://mcp.replit.com/server/mcp")
        );
        // Execute a parsed plan against cofi, then run two daemon ticks.
        std::fs::write(
            dir.join("note.md"),
            "# N\n\nDaemon marmalade routine text for the bot to find and reuse daily.",
        )
        .unwrap();
        assert!(run_cli(&["connect".into(), "add-cofi".into(), "svc".into()]).is_ok());
        let bot = find_bot("svc").unwrap();
        let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
        let out = execute_plan(&bot, &plan, &mut held);
        assert!(out[0].contains("kb_list"));
        assert!(run_cli(&[
            "routine".into(),
            "create".into(),
            "tick".into(),
            "svc".into()
        ])
        .is_ok());
        assert!(run_cli(&[
            "routine".into(),
            "step".into(),
            "tick".into(),
            "cofi".into(),
            "kb_list".into(),
            "{}".into()
        ])
        .is_ok());
        let done = daemon("svc", Some(2), 1).unwrap();
        assert!(done.contains("2 tick"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn p0_remove_delete_and_site_guard() {
        let _guard = env_guard();
        let dir = std::env::temp_dir().join(format!("gcb-p0-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("GROK_CONNECT_HOME", &dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("GROK_KB_DIR", &dir);
        assert!(run_cli(&["bot".into(), "create".into(), "throwaway".into()]).is_ok());
        assert!(run_cli(&["connect".into(), "add-cofi".into(), "throwaway".into()]).is_ok());
        // connect remove drops the connection; tools <bot> <conn> then errors
        let out = run_cli(&[
            "connect".into(),
            "remove".into(),
            "throwaway".into(),
            "cofi".into(),
        ])
        .unwrap();
        assert!(out.contains("Removed connection cofi"), "{out}");
        assert!(run_cli(&["tools".into(), "throwaway".into(), "cofi".into()]).is_err());
        // site guard: unreachable endpoint must not save by default
        let plan = analyze_site("http://127.0.0.1:9/mcp", "");
        assert!(
            !plan.reachable,
            "plan should be unreachable: {}",
            plan.report
        );
        assert!(save_site("throwaway", "local", "http://127.0.0.1:9/mcp", "", &plan).is_err());
        assert!(save_site_confirmed(
            "throwaway",
            "local",
            "http://127.0.0.1:9/mcp",
            "",
            &plan,
            true
        )
        .is_ok());
        // bot delete cascades routines
        assert!(run_cli(&[
            "routine".into(),
            "create".into(),
            "gone".into(),
            "throwaway".into()
        ])
        .is_ok());
        let out = run_cli(&["bot".into(), "delete".into(), "throwaway".into()]).unwrap();
        assert!(out.contains("Deleted bot throwaway"), "{out}");
        assert!(find_bot("throwaway").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn site_builder_hints_and_save() {
        let _guard = env_guard();
        let hints = doc_hints(
            "Welcome\nUse OAuth sign-in with scope api:v0\nRun it with npx my-server\nJust a story",
        );
        assert_eq!(hints.len(), 2);
        let dir = std::env::temp_dir().join(format!("gcb-site-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("GROK_CONNECT_HOME", &dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(run_cli(&["bot".into(), "create".into(), "multi".into()]).is_ok());
        let plan = SitePlan {
            auth: "oauth".into(),
            scopes: "api:v0 offline_access".into(),
            report: "test plan".into(),
            kind: "http".into(),
            reachable: true,
            guessed: false,
        };
        let out = save_site(
            "multi",
            "newsite",
            "https://example.com/mcp",
            "https://example.com/docs",
            &plan,
        )
        .unwrap();
        assert!(out.contains("login multi newsite"));
        let bot = find_bot("multi").unwrap();
        let conn = bot
            .connections
            .iter()
            .find(|c| c.name == "newsite")
            .unwrap();
        assert_eq!(conn.url.as_deref(), Some("https://example.com/mcp"));
        assert_eq!(conn.auth, "oauth");
        assert!(dir.join("sites/multi-newsite.md").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn song_args_and_ids() {
        let simple = build_create_args("happy robot", "", "", "", false, "k1").unwrap();
        assert_eq!(simple["description"], "happy robot");
        assert_eq!(simple["idempotency_key"], "k1");
        let custom = build_create_args(
            "",
            "full lyrics here",
            "acoustic folk",
            "Robot Song",
            false,
            "k2",
        )
        .unwrap();
        assert_eq!(custom["lyrics"], "full lyrics here");
        assert_eq!(custom["style"], "acoustic folk");
        assert!(build_create_args("mix", "lyrics", "", "", false, "k3").is_err());
        assert!(build_create_args("", "", "", "", false, "k4").is_err());
        assert_eq!(
            clip_ids("{\"clip_ids\":[\"a1\",\"b2\"],\"id\":\"a1\"}"),
            vec!["a1", "b2"]
        );
        let dir = std::env::temp_dir().join(format!("gcb-song-{}.txt", std::process::id()));
        std::fs::write(&dir, "words from a file").unwrap();
        assert_eq!(
            read_value(&format!("@{}", dir.display())).unwrap(),
            "words from a file"
        );
        let _ = std::fs::remove_file(&dir);
    }
    #[test]
    fn cofi_search_and_strip() {
        assert!(
            cofi::strip_html("<p>Hello <b>world</b></p><script>bad</script>").contains("Hello")
        );
        assert!(!cofi::strip_html("<p>Hello</p><script>bad</script>").contains("bad"));
        assert!(mcp::parse_http_body(
            "data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"ok\":true}}\n",
            2
        )
        .is_ok());
    }
    #[test]
    fn default_font_scale_is_readable() {
        // 1.2 = 20% above the OS-native size; gui applies it via
        // set_zoom_factor so Retina (native 2.0) never drops to 0.5x.
        assert_eq!(default_font_scale(), 1.2);
        assert_eq!(Settings::default().font_scale, 1.2);
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.font_scale, 1.2);
    }
    #[test]
    fn tool_cache_staleness_over_six_months() {
        assert!(tool_cache_is_stale("2020-01-01T00:00:00-0500"));
        assert!(tool_cache_age_note("2020-01-01T00:00:00-0500").contains("over 6 months"));
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        assert!(!tool_cache_is_stale(&today));
        assert_eq!(tool_cache_age_days("not-a-date"), None);
    }
}
