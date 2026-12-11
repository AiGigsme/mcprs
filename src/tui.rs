//! In-app screen for grok-connect-bot: menus and forms, no JSON typing.
//! Pick a job, answer plain prompts, and the app calls the held MCP tools.
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Terminal,
};
use std::collections::HashMap;
use std::time::Duration;

use crate::{
    build_create_args, call_tool, clip_ids, daemon_install, daemon_status, daemon_uninstall,
    find_bot, home, list_tools, load, oauth, run_routine, save, Routine, Step,
};

#[derive(Clone, PartialEq)]
enum Screen {
    Menu,
    Form,
    Songs,
    Result,
    Routines,
    AlwaysOn,
    ToolsConns,
    ToolsList,
    GenericForm,
    GenericPreview,
    Working,
}

#[derive(Clone)]
pub struct GenProp {
    pub name: String,
    pub kind: String,
    pub required: bool,
    pub desc: String,
}

pub fn schema_props(tool: &serde_json::Value) -> Vec<GenProp> {
    let schema = tool
        .get("inputSchema")
        .cloned()
        .unwrap_or(serde_json::json!({}));
    let required: Vec<String> = schema
        .get("required")
        .and_then(|r| r.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    if let Some(props) = schema.get("properties").and_then(|p| p.as_object()) {
        for (name, def) in props {
            let kind = def
                .get("enum")
                .map(|_| "enum".to_string())
                .unwrap_or_else(|| {
                    def.get("type")
                        .and_then(|x| x.as_str())
                        .unwrap_or("string")
                        .to_string()
                });
            let desc = def
                .get("description")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .chars()
                .take(90)
                .collect();
            out.push(GenProp {
                required: required.contains(name),
                name: name.clone(),
                kind,
                desc,
            });
        }
    }
    out.sort_by_key(|p| !p.required);
    out
}

pub fn parse_typed_value(raw: &str, kind: &str) -> serde_json::Value {
    let raw = raw.trim();
    match kind {
        "integer" => raw
            .parse::<i64>()
            .map(serde_json::Value::from)
            .unwrap_or_else(|_| serde_json::Value::String(raw.to_string())),
        "number" => raw
            .parse::<f64>()
            .map(serde_json::Value::from)
            .unwrap_or_else(|_| serde_json::Value::String(raw.to_string())),
        "boolean" => serde_json::Value::Bool(matches!(
            raw.to_lowercase().as_str(),
            "y" | "yes" | "true" | "1"
        )),
        "array" => serde_json::from_str(raw).unwrap_or_else(|_| {
            serde_json::Value::Array(
                raw.split(',')
                    .map(|s| serde_json::Value::String(s.trim().to_string()))
                    .collect(),
            )
        }),
        "object" => serde_json::from_str(raw).unwrap_or(serde_json::json!({})),
        _ => serde_json::Value::String(raw.to_string()),
    }
}

#[derive(Clone)]
struct Flow {
    kind: String, // create-simple | create-custom | ask
    step: usize,
    fields: Vec<String>,
}

#[derive(Clone)]
pub struct SongItem {
    pub id: String,
    pub title: String,
    pub status: String,
}

pub fn parse_library(text: &str) -> Vec<SongItem> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let arr = v
        .as_array()
        .cloned()
        .or_else(|| v.get("items").and_then(|a| a.as_array()).cloned())
        .or_else(|| v.get("clips").and_then(|a| a.as_array()).cloned())
        .or_else(|| v.get("songs").and_then(|a| a.as_array()).cloned())
        .unwrap_or_default();
    arr.iter()
        .map(|it| SongItem {
            id: it
                .get("id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            title: it
                .get("title")
                .and_then(|x| x.as_str())
                .or_else(|| it.get("name").and_then(|x| x.as_str()))
                .unwrap_or("Untitled")
                .to_string(),
            status: it
                .get("status")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
        })
        .filter(|s| !s.id.is_empty())
        .collect()
}

const MENU: &[&str] = &[
    "Create a song",
    "Create with my lyrics and style",
    "Ask the bot to do a task",
    "Use any tool",
    "My songs",
    "Routines",
    "Always-on routines",
    "Connections",
    "Sign in to a site",
    "Add a new site",
    "Quit",
];

struct Ui {
    bot_name: String,
    screen: Screen,
    menu_idx: usize,
    input: String,
    cursor: usize,
    prompt: String,
    flow: Option<Flow>,
    result: String,
    scroll: u16,
    songs: Vec<SongItem>,
    song_idx: usize,
    gen_conns: Vec<String>,
    gen_conn: String,
    gen_conn_idx: usize,
    gen_tools: Vec<serde_json::Value>,
    gen_idx: usize,
    gen_tool: String,
    gen_props: Vec<GenProp>,
    gen_step: usize,
    gen_values: Vec<(String, serde_json::Value)>,
    job_rx: Option<std::sync::mpsc::Receiver<String>>,
    job_tick: usize,
    pending_login: Option<String>,
    always_text: String,
    routines: Vec<Routine>,
    routine_idx: usize,
    status: String,
}

impl Ui {
    fn new(bot_name: &str) -> Self {
        Self {
            bot_name: bot_name.to_string(),
            screen: Screen::Menu,
            menu_idx: 0,
            input: String::new(),
            cursor: 0,
            prompt: String::new(),
            flow: None,
            result: String::new(),
            scroll: 0,
            songs: Vec::new(),
            song_idx: 0,
            routines: Vec::new(),
            routine_idx: 0,
            pending_login: None,
            always_text: String::new(),
            gen_conns: Vec::new(),
            gen_conn: String::new(),
            gen_conn_idx: 0,
            gen_tools: Vec::new(),
            gen_idx: 0,
            gen_tool: String::new(),
            gen_props: Vec::new(),
            gen_step: 0,
            gen_values: Vec::new(),
            job_rx: None,
            job_tick: 0,
            status: "Pick a job. Up and Down move, Enter chooses.".into(),
        }
    }
    fn insert(&mut self, text: &str) {
        let clean = text.replace("\r\n", "\n").replace('\r', "\n");
        for c in clean.chars() {
            let byte = self
                .input
                .char_indices()
                .nth(self.cursor)
                .map(|(b, _)| b)
                .unwrap_or(self.input.len());
            self.input.insert(byte, c);
            self.cursor += 1;
        }
    }
    fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let a = self
            .input
            .char_indices()
            .nth(self.cursor - 1)
            .map(|(b, _)| b)
            .unwrap_or(0);
        let b = self
            .input
            .char_indices()
            .nth(self.cursor)
            .map(|(b, _)| b)
            .unwrap_or(self.input.len());
        self.input.replace_range(a..b, "");
        self.cursor -= 1;
    }
    fn start_flow(&mut self, kind: &str, prompt: &str) {
        self.flow = Some(Flow {
            kind: kind.to_string(),
            step: 0,
            fields: Vec::new(),
        });
        self.prompt = prompt.to_string();
        self.input.clear();
        self.cursor = 0;
        self.screen = Screen::Form;
    }
    fn show_result(&mut self, text: String) {
        self.result = text;
        self.scroll = 0;
        self.screen = Screen::Result;
    }
    fn suno_call(&mut self, tool: &str, args: serde_json::Value) -> Result<String, String> {
        let bot = find_bot(&self.bot_name)?;
        let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
        call_tool(&bot, "suno", tool, &args, held.get_mut("suno"))
    }
    fn open_tools_conns(&mut self) {
        match find_bot(&self.bot_name) {
            Ok(bot) => {
                self.gen_conns = bot.connections.iter().map(|c| c.name.clone()).collect();
                self.gen_conn_idx = 0;
                self.screen = Screen::ToolsConns;
                self.status = "Pick a site, then Enter. Esc goes back.".into();
            }
            Err(e) => self.show_result(e),
        }
    }
    fn open_tools_list(&mut self) {
        let Some(conn_name) = self.gen_conns.get(self.gen_conn_idx).cloned() else {
            return;
        };
        self.gen_conn = conn_name.clone();
        let bot = match find_bot(&self.bot_name) {
            Ok(b) => b,
            Err(e) => {
                self.show_result(e);
                return;
            }
        };
        let Some(conn) = bot.connections.iter().find(|c| c.name == conn_name) else {
            self.show_result("That site is gone.".into());
            return;
        };
        match list_tools(&bot, conn) {
            Ok(tools) => {
                self.gen_tools = tools.as_array().cloned().unwrap_or_default();
                self.gen_idx = 0;
                self.screen = Screen::ToolsList;
                self.status = "Pick a tool, then Enter to fill its form.".into();
            }
            Err(e) => self.show_result(format!("That site gave no tools:\n{e}")),
        }
    }
    fn start_generic_form(&mut self) {
        let Some(tool) = self.gen_tools.get(self.gen_idx).cloned() else {
            return;
        };
        self.gen_tool = tool
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .to_string();
        self.gen_props = schema_props(&tool);
        self.gen_step = 0;
        self.gen_values = Vec::new();
        self.input.clear();
        self.cursor = 0;
        if self.gen_props.is_empty() {
            self.screen = Screen::GenericPreview;
        } else {
            let prop = &self.gen_props[0];
            self.prompt = format!(
                "{} ({}{}): {}",
                prop.name,
                prop.kind,
                if prop.required {
                    ", needed"
                } else {
                    ", can be blank"
                },
                prop.desc
            );
            self.screen = Screen::GenericForm;
        }
    }
    fn submit_generic(&mut self) {
        let raw = self.input.trim().to_string();
        self.input.clear();
        self.cursor = 0;
        let Some(prop) = self.gen_props.get(self.gen_step).cloned() else {
            self.screen = Screen::GenericPreview;
            return;
        };
        if raw.is_empty() && prop.required {
            self.prompt = format!("{} is needed. Type a value, then Enter.", prop.name);
            return;
        }
        if !raw.is_empty() {
            self.gen_values
                .push((prop.name.clone(), parse_typed_value(&raw, &prop.kind)));
        }
        self.gen_step += 1;
        if self.gen_step >= self.gen_props.len() {
            self.screen = Screen::GenericPreview;
            self.status = "Enter runs it. Esc goes back.".into();
        } else {
            let next = &self.gen_props[self.gen_step];
            self.prompt = format!(
                "{} ({}{}): {}",
                next.name,
                next.kind,
                if next.required {
                    ", needed"
                } else {
                    ", can be blank"
                },
                next.desc
            );
        }
    }
    fn generic_args(&self) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        for (k, v) in &self.gen_values {
            obj.insert(k.clone(), v.clone());
        }
        serde_json::Value::Object(obj)
    }
    fn call_generic(&mut self) {
        let bot = match find_bot(&self.bot_name) {
            Ok(b) => b,
            Err(e) => {
                self.show_result(e);
                return;
            }
        };
        let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
        let held_conn = held.get_mut(&self.gen_conn);
        match call_tool(
            &bot,
            &self.gen_conn,
            &self.gen_tool,
            &self.generic_args(),
            held_conn,
        ) {
            Ok(r) => self.show_result(format!(
                "{}.{} answered:\n{r}",
                self.gen_conn, self.gen_tool
            )),
            Err(e) => self.show_result(format!("{}.{} failed:\n{e}", self.gen_conn, self.gen_tool)),
        }
    }
    fn start_working(&mut self, rx: std::sync::mpsc::Receiver<String>) {
        self.job_rx = Some(rx);
        self.job_tick = 0;
        self.screen = Screen::Working;
        self.status = "Working. Esc goes back; the job may still finish behind the scenes.".into();
    }
    fn submit_form(&mut self) {
        let text = self.input.trim().to_string();
        self.input.clear();
        self.cursor = 0;
        let Some(mut flow) = self.flow.take() else {
            return;
        };
        match flow.kind.as_str() {
            "ask" => {
                let (tx, rx) = std::sync::mpsc::channel();
                let bot_name = self.bot_name.clone();
                std::thread::spawn(move || {
                    let out = match crate::ask_bot(&bot_name, &text, true) {
                        Ok(r) => r,
                        Err(e) => format!("It did not work:\n{e}"),
                    };
                    let _ = tx.send(out);
                });
                self.start_working(rx);
            }
            "create-simple" => {
                if flow.step == 0 {
                    flow.fields.push(text);
                    flow.step = 1;
                    self.prompt = "Publish it when it is done? Type y or n.".into();
                    self.flow = Some(flow);
                } else {
                    let publish =
                        text.eq_ignore_ascii_case("y") || text.eq_ignore_ascii_case("yes");
                    self.create_song("", &flow.fields[0], "", "", publish);
                }
            }
            "create-custom" => {
                flow.fields.push(text.clone());
                match flow.step {
                    0 => {
                        flow.step = 1;
                        self.prompt = "Style. Example: acoustic folk, warm vocal.".into();
                        self.flow = Some(flow);
                    }
                    1 => {
                        flow.step = 2;
                        self.prompt = "Your full lyrics. Ctrl+J adds a new line.".into();
                        self.flow = Some(flow);
                    }
                    2 => {
                        flow.step = 3;
                        self.prompt = "Publish it when it is done? Type y or n.".into();
                        self.flow = Some(flow);
                    }
                    _ => {
                        let publish =
                            text.eq_ignore_ascii_case("y") || text.eq_ignore_ascii_case("yes");
                        let (title, style, lyrics) = (
                            flow.fields[0].clone(),
                            flow.fields[1].clone(),
                            flow.fields[2].clone(),
                        );
                        self.create_song(&title, "", &style, &lyrics, publish);
                    }
                }
            }
            "signin" => {
                self.pending_login = Some(text);
            }
            "new-routine" => {
                flow.fields.push(text.clone());
                match flow.step {
                    0 => {
                        flow.step = 1;
                        self.prompt = "How often, in minutes? Example: 1440 for daily. 0 means every daemon check.".into();
                        self.flow = Some(flow);
                    }
                    1 => {
                        flow.step = 2;
                        self.prompt = "Describe the song for this routine, in plain words.".into();
                        self.flow = Some(flow);
                    }
                    _ => {
                        let name = flow.fields[0].clone();
                        let every: u64 = flow.fields[1].parse().unwrap_or(1440);
                        let desc = flow.fields[2].clone();
                        let mut list: Vec<Routine> = load("routines.json");
                        list.retain(|r| r.name != name);
                        let args = serde_json::json!({"description": desc, "idempotency_key": format!("{name}-start")});
                        let mut routine = Routine {
                            name: name.clone(),
                            bot: self.bot_name.clone(),
                            every_mins: Some(every),
                            steps: vec![Step::tool_step("suno", "audio-create", args)],
                            approval_state: "approved".to_string(),
                            ..Default::default()
                        };
                        routine.approval_hash = crate::routine_hash(&routine);
                        list.push(routine);
                        match save("routines.json", &list) {
                            Ok(()) => self.show_result(format!("Routine {name} is saved. It runs every {every} minutes while always-on is on.\nTurn it on in Always-on routines.")),
                            Err(e) => self.show_result(format!("Could not save the routine:\n{e}")),
                        }
                    }
                }
            }
            "generic-what" => {
                let what = text.to_lowercase();
                let hint = if what.contains("song") {
                    "Use Create a song for a normal song.\n\nFor advanced inputs such as controls, custom models or reference audio, use the CLI command:\n  tool demo suno audio-create\n  call demo suno audio-create @args.json --yes"
                } else if what.contains("cover") {
                    "Covers are advanced. Use the CLI command:\n  tool demo suno audio-covers-create\n  call demo suno audio-covers-create @args.json --yes"
                } else if what.contains("person") || what.contains("voice") {
                    "Voices and characters are advanced. Use the CLI commands:\n  tools demo suno\n  tool demo suno voices-list"
                } else {
                    "That is advanced. See all 63 tools with:\n  tools demo suno\nThen view inputs with: tool demo suno TOOL_NAME"
                };
                self.show_result(hint.to_string());
            }
            "add-site" => {
                flow.fields.push(text);
                match flow.step {
                    0 => {
                        flow.step = 1;
                        self.prompt =
                            "The site's MCP url. Example: https://mcp.replit.com/server/mcp".into();
                        self.flow = Some(flow);
                    }
                    1 => {
                        flow.step = 2;
                        self.prompt = "Its docs url, or just press Enter to skip. The app reads it for login clues.".into();
                        self.flow = Some(flow);
                    }
                    _ => {
                        let (name, mcp_url, docs_url) = (
                            flow.fields[0].clone(),
                            flow.fields[1].clone(),
                            flow.fields[2].clone(),
                        );
                        self.status = "Working... reading the docs and probing the site.".into();
                        let plan = crate::analyze_site(&mcp_url, &docs_url);
                        match crate::save_site(&self.bot_name, &name, &mcp_url, &docs_url, &plan) {
                            Ok(report) => self.show_result(format!("{report}\n\nClose the app, run that login line in a terminal, then open the app again. The daemon can then use this site in routines.")),
                            Err(e) => self.show_result(format!("Could not save the site:\n{e}")),
                        }
                    }
                }
            }
            _ => {}
        }
    }
    fn create_song(
        &mut self,
        title: &str,
        description: &str,
        style: &str,
        lyrics: &str,
        publish: bool,
    ) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let key = format!("gcb-app-{secs}-{}", std::process::id());
        let args = match build_create_args(description, lyrics, style, title, false, &key) {
            Ok(a) => a,
            Err(e) => {
                self.show_result(e);
                return;
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let bot_name = self.bot_name.clone();
        std::thread::spawn(move || {
            let call = |tool: &str, a: serde_json::Value| -> Result<String, String> {
                let bot = find_bot(&bot_name)?;
                let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
                call_tool(&bot, "suno", tool, &a, held.get_mut("suno"))
            };
            let out = match call("audio-create", args) {
                Ok(made) => {
                    let ids = clip_ids(&made);
                    let mut out = format!("Suno started your song.\n{made}");
                    if !ids.is_empty() {
                        if let Ok(done) = call(
                            "audio-wait",
                            serde_json::json!({"ids": ids, "until": "complete"}),
                        ) {
                            out.push_str(&format!("\n\nFinished:\n{done}"));
                        }
                        if publish {
                            for id in &ids {
                                match call(
                                    "audio-settings",
                                    serde_json::json!({"id": id, "visibility": "public"}),
                                ) {
                                    Ok(r) => out.push_str(&format!("\n\nPublished {id}: {r}")),
                                    Err(e) => {
                                        out.push_str(&format!("\n\nPublish {id} failed: {e}"))
                                    }
                                }
                            }
                        }
                    }
                    out
                }
                Err(e) => format!("Suno did not start the song:\n{e}"),
            };
            let _ = tx.send(out);
        });
        self.start_working(rx);
    }
    fn open_songs(&mut self) {
        self.status = "Working... getting your songs.".into();
        match self.suno_call("library-list", serde_json::json!({"limit": 20})) {
            Ok(text) => {
                self.songs = parse_library(&text);
                self.song_idx = 0;
                self.screen = Screen::Songs;
                self.status =
                    "Up and Down pick a song. P publishes, U makes it private, Enter shows it."
                        .into();
                if self.songs.is_empty() {
                    self.result = format!("No songs came back. Raw answer:\n{text}");
                    self.screen = Screen::Result;
                }
            }
            Err(e) => self.show_result(format!("Could not get your songs:\n{e}")),
        }
    }
    fn open_routines(&mut self) {
        self.routines = load::<Vec<Routine>>("routines.json")
            .into_iter()
            .filter(|r| r.bot == self.bot_name)
            .collect();
        self.routine_idx = 0;
        self.screen = Screen::Routines;
        self.status =
            "Enter runs the picked routine now. The daemon still runs in a terminal.".into();
    }
    fn open_connections(&mut self) {
        let bot = match find_bot(&self.bot_name) {
            Ok(b) => b,
            Err(e) => {
                self.show_result(e);
                return;
            }
        };
        let mut out = format!("Bot {}\n", self.bot_name);
        for conn in &bot.connections {
            out.push_str(&format!("\n[{}] {}\n", conn.name, conn.kind));
            if conn.auth == "oauth" {
                out.push_str(&format!(
                    "{}\n",
                    oauth::token_info(&home(), &self.bot_name, &conn.name)
                ));
            }
            match list_tools(&bot, conn) {
                Ok(t) => out.push_str(&format!(
                    "tools: ok, {} found\n",
                    t.as_array().map(|a| a.len()).unwrap_or(0)
                )),
                Err(e) => out.push_str(&format!("tools: FAILED - {e}\n")),
            }
        }
        out.push_str("\nRoutines:\n");
        let routines: Vec<Routine> = load("routines.json");
        let last: std::collections::HashMap<String, u64> = load("daemon_state.json");
        let mine: Vec<&Routine> = routines.iter().filter(|r| r.bot == self.bot_name).collect();
        if mine.is_empty() {
            out.push_str("none yet\n");
        }
        for r in mine {
            let ran = last
                .get(&r.name)
                .map(|s| format!("last run epoch {s}"))
                .unwrap_or_else(|| "never run".into());
            out.push_str(&format!(
                "- {} every {:?} min, {}\n",
                r.name, r.every_mins, ran
            ));
        }
        self.show_result(out);
    }
    fn open_always(&mut self) {
        self.always_text = daemon_status(&self.bot_name);
        self.screen = Screen::AlwaysOn;
        self.status = "I turns always-on on. U turns it off. R checks again. Esc goes back.".into();
    }
    fn menu_enter(&mut self) {
        match self.menu_idx {
            0 => self.start_flow("create-simple", "Describe your song in plain words."),
            1 => self.start_flow("create-custom", "Song title."),
            2 => self.start_flow("ask", "What should the bot do? Plain words are fine."),
            3 => self.open_tools_conns(),
            4 => self.open_songs(),
            5 => self.open_routines(),
            6 => self.open_always(),
            7 => self.open_connections(),
            8 => self.start_flow("signin", "Which site? Type its name, example: suno"),
            9 => self.start_flow("add-site", "Name for the new site. Example: replit"),
            _ => self.status = "__quit__".into(),
        }
    }
}

fn draw(frame: &mut ratatui::Frame, ui: &Ui) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(6),
            Constraint::Length(5),
            Constraint::Length(1),
        ])
        .split(frame.area());
    frame.render_widget(
        Paragraph::new(format!(
            " grok-connect-bot  |  bot: {}  |  no JSON, just pick and type ",
            ui.bot_name
        ))
        .style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        chunks[0],
    );
    let body: Vec<Line> = match ui.screen {
        Screen::Menu => MENU
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let mark = if i == ui.menu_idx { ">" } else { " " };
                let style = if i == ui.menu_idx {
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                Line::from(Span::styled(format!("{mark} {}", item), style))
            })
            .collect(),
        Screen::Songs => {
            let mut lines = vec![Line::from("My songs (newest first):"), Line::from("")];
            for (i, s) in ui.songs.iter().enumerate() {
                let mark = if i == ui.song_idx { ">" } else { " " };
                lines.push(Line::from(format!(
                    "{mark} {} [{}] {}",
                    s.title, s.status, s.id
                )));
            }
            lines
        }
        Screen::Routines => {
            let mut lines = vec![
                Line::from("Routines (Enter runs it now, N makes a new song routine):"),
                Line::from(""),
            ];
            if ui.routines.is_empty() {
                lines.push(Line::from("No routines for this bot yet."));
            }
            for (i, r) in ui.routines.iter().enumerate() {
                let mark = if i == ui.routine_idx { ">" } else { " " };
                lines.push(Line::from(format!(
                    "{mark} {} - {} step(s)",
                    r.name,
                    r.steps.len()
                )));
            }
            lines
        }
        Screen::Form => vec![
            Line::from(ui.prompt.clone()),
            Line::from(""),
            Line::from("Type below, then Enter. Ctrl+J adds a line. Esc goes back."),
        ],
        Screen::AlwaysOn => {
            let mut lines: Vec<Line> = ui
                .always_text
                .lines()
                .map(|l| Line::from(l.to_string()))
                .collect();
            lines.push(Line::from(""));
            lines.push(Line::from(
                "I = turn always-on on    U = turn it off    R = check again",
            ));
            lines
        }
        Screen::ToolsConns => {
            let mut lines = vec![Line::from("Pick a site:"), Line::from("")];
            for (i, c) in ui.gen_conns.iter().enumerate() {
                lines.push(Line::from(format!(
                    "{} {}",
                    if i == ui.gen_conn_idx { ">" } else { " " },
                    c
                )));
            }
            lines
        }
        Screen::ToolsList => {
            let mut lines = vec![
                Line::from(format!("Tools on {}:", ui.gen_conn)),
                Line::from(""),
            ];
            for (i, tool) in ui.gen_tools.iter().enumerate() {
                let name = tool.get("name").and_then(|n| n.as_str()).unwrap_or("?");
                lines.push(Line::from(format!(
                    "{} {}",
                    if i == ui.gen_idx { ">" } else { " " },
                    name
                )));
            }
            lines
        }
        Screen::GenericForm => vec![
            Line::from(ui.prompt.clone()),
            Line::from(""),
            Line::from("Type below, then Enter. Blank skips a field that can be blank."),
        ],
        Screen::GenericPreview => {
            vec![
                Line::from(format!("{}.{}", ui.gen_conn, ui.gen_tool)),
                Line::from(""),
                Line::from(serde_json::to_string_pretty(&ui.generic_args()).unwrap_or_default()),
                Line::from(""),
                Line::from("Enter runs it. Esc goes back."),
            ]
        }
        Screen::Working => {
            let frames = ["-", "\\", "|", "/"];
            vec![
                Line::from(format!("{} Working...", frames[ui.job_tick % 4])),
                Line::from(""),
                Line::from(
                    "This can take a minute for a song. Esc goes back; the job may still finish.",
                ),
            ]
        }
        Screen::Result => ui
            .result
            .lines()
            .map(|l| Line::from(l.to_string()))
            .collect(),
    };
    let scroll = if matches!(ui.screen, Screen::Result) {
        ui.scroll
    } else {
        0
    };
    let screen_name = match ui.screen {
        Screen::Menu => "Home",
        Screen::Form => "Answer",
        Screen::Songs => "My songs",
        Screen::Result => "Result (Esc back, Home menu)",
        Screen::Routines => "Routines",
        Screen::AlwaysOn => "Always-on",
        Screen::ToolsConns => "Use any tool: pick a site",
        Screen::ToolsList => "Use any tool: pick a tool",
        Screen::GenericForm => "Use any tool: fill the form",
        Screen::GenericPreview => "Use any tool: check and run",
        Screen::Working => "Working",
    };
    frame.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!("Grok Bot - {screen_name}")),
            )
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        chunks[1],
    );
    let input_title = if matches!(ui.screen, Screen::Form | Screen::GenericForm) {
        ui.prompt.as_str()
    } else {
        "No typing needed here"
    };
    frame.render_widget(
        Paragraph::new(ui.input.as_str())
            .block(Block::default().borders(Borders::ALL).title(input_title))
            .wrap(Wrap { trim: false }),
        chunks[2],
    );
    if matches!(ui.screen, Screen::Form | Screen::GenericForm) {
        let before: String = ui.input.chars().take(ui.cursor).collect();
        let line_no = before.matches('\n').count() as u16;
        let col = before
            .rsplit('\n')
            .next()
            .map(|s| s.chars().count())
            .unwrap_or(0) as u16;
        frame.set_cursor_position((chunks[2].x + 1 + col, chunks[2].y + 1 + line_no.min(2)));
    }
    frame.render_widget(
        Paragraph::new(ui.status.as_str()).style(Style::default().fg(Color::DarkGray)),
        chunks[3],
    );
}

pub fn run(bot_name: &str) -> Result<(), Box<dyn std::error::Error>> {
    // Prove the bot exists before opening the screen.
    let _ = find_bot(bot_name)?;
    enable_raw_mode()?;
    let mut stdout = std::io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        crossterm::event::EnableBracketedPaste
    )?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let mut ui = Ui::new(bot_name);
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        loop {
            if ui.status == "__quit__" {
                break;
            }
            if matches!(ui.screen, Screen::Working) {
                ui.job_tick += 1;
                if let Some(rx) = &ui.job_rx {
                    match rx.try_recv() {
                        Ok(text) => {
                            ui.job_rx = None;
                            ui.show_result(text);
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            ui.job_rx = None;
                            ui.show_result("The job stopped with no answer.".into());
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    }
                }
            }
            terminal.draw(|f| draw(f, &ui))?;
            if let Some(conn_name) = ui.pending_login.take() {
                // Leave the app screen, do the browser sign-in in the plain terminal, then come back.
                disable_raw_mode()?;
                execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
                terminal.show_cursor()?;
                let bot = find_bot(&ui.bot_name);
                let outcome = bot.and_then(|b| {
                    let conn = b.connections.iter().find(|c| c.name == conn_name).ok_or_else(|| format!("no site named {conn_name}"))?;
                    let url = conn.url.clone().ok_or("that site has no url")?;
                    if conn.auth != "oauth" { return Err("that site does not use browser sign-in. Its login is a token; do it once from a terminal, then it is held.".into()); }
                    oauth::login(&home(), &ui.bot_name, &conn_name, &url)
                });
                match outcome {
                    Ok(r) => println!("{r}"),
                    Err(e) => println!("Sign-in did not finish: {e}"),
                }
                println!("Press Enter to return to the app.");
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                enable_raw_mode()?;
                execute!(
                    terminal.backend_mut(),
                    EnterAlternateScreen,
                    crossterm::event::EnableBracketedPaste
                )?;
                ui.status = "Back in the app. Check Connections to see the held sign-in.".into();
                ui.screen = Screen::Menu;
                continue;
            }
            if event::poll(Duration::from_millis(50))? {
                let ev = event::read()?;
                if let Event::Paste(text) = ev {
                    if matches!(ui.screen, Screen::Form | Screen::GenericForm) {
                        ui.insert(&text);
                    }
                    continue;
                }
                let Event::Key(key) = ev else { continue };
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                match ui.screen {
                    Screen::Menu => match key.code {
                        KeyCode::Up => ui.menu_idx = ui.menu_idx.saturating_sub(1),
                        KeyCode::Down => ui.menu_idx = (ui.menu_idx + 1).min(MENU.len() - 1),
                        KeyCode::Enter => ui.menu_enter(),
                        KeyCode::Char('q') => break,
                        KeyCode::Esc => break,
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        _ => {}
                    },
                    Screen::Form => match key.code {
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        KeyCode::Enter if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            ui.insert("\n")
                        }
                        KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            ui.insert("\n")
                        }
                        KeyCode::Enter => ui.submit_form(),
                        KeyCode::Backspace => ui.backspace(),
                        KeyCode::Left => {
                            if ui.cursor > 0 {
                                ui.cursor -= 1;
                            }
                        }
                        KeyCode::Right => {
                            if ui.cursor < ui.input.chars().count() {
                                ui.cursor += 1;
                            }
                        }
                        KeyCode::Char(c) => {
                            let s = c.to_string();
                            ui.insert(&s);
                        }
                        KeyCode::Esc => {
                            ui.flow = None;
                            ui.screen = Screen::Menu;
                        }
                        _ => {}
                    },
                    Screen::Songs => match key.code {
                        KeyCode::Home => ui.screen = Screen::Menu,
                        KeyCode::Up => ui.song_idx = ui.song_idx.saturating_sub(1),
                        KeyCode::Down => {
                            ui.song_idx = (ui.song_idx + 1).min(ui.songs.len().saturating_sub(1))
                        }
                        KeyCode::Char('p') | KeyCode::Char('P') => {
                            if let Some(s) = ui.songs.get(ui.song_idx).cloned() {
                                match ui.suno_call(
                                    "audio-settings",
                                    serde_json::json!({"id": s.id, "visibility": "public"}),
                                ) {
                                    Ok(r) => ui.show_result(format!("Published {}.\n{r}", s.title)),
                                    Err(e) => ui.show_result(format!("Publish failed:\n{e}")),
                                }
                            }
                        }
                        KeyCode::Char('u') | KeyCode::Char('U') => {
                            if let Some(s) = ui.songs.get(ui.song_idx).cloned() {
                                match ui.suno_call(
                                    "audio-settings",
                                    serde_json::json!({"id": s.id, "visibility": "private"}),
                                ) {
                                    Ok(r) => {
                                        ui.show_result(format!("Made {} private.\n{r}", s.title))
                                    }
                                    Err(e) => ui.show_result(format!("That failed:\n{e}")),
                                }
                            }
                        }
                        KeyCode::Enter => {
                            if let Some(s) = ui.songs.get(ui.song_idx).cloned() {
                                match ui
                                    .suno_call("audio-retrieve", serde_json::json!({"id": s.id}))
                                {
                                    Ok(r) => ui.show_result(r),
                                    Err(e) => ui.show_result(format!("That failed:\n{e}")),
                                }
                            }
                        }
                        KeyCode::Char('r') | KeyCode::Char('R') => ui.open_songs(),
                        KeyCode::Esc => ui.screen = Screen::Menu,
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        _ => {}
                    },
                    Screen::Routines => match key.code {
                        KeyCode::Char('n') | KeyCode::Char('N') => ui.start_flow(
                            "new-routine",
                            "Name for the new routine. Example: morning-song",
                        ),
                        KeyCode::Up => ui.routine_idx = ui.routine_idx.saturating_sub(1),
                        KeyCode::Down => {
                            ui.routine_idx =
                                (ui.routine_idx + 1).min(ui.routines.len().saturating_sub(1))
                        }
                        KeyCode::Enter => {
                            if let Some(r) = ui.routines.get(ui.routine_idx).cloned() {
                                let mut held: HashMap<String, crate::mcp::StdioConn> =
                                    HashMap::new();
                                match run_routine(&r, &mut held) {
                                    Ok(log) => ui.show_result(log.join("\n")),
                                    Err(e) => ui.show_result(format!("Routine failed:\n{e}")),
                                }
                            }
                        }
                        KeyCode::Esc => ui.screen = Screen::Menu,
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        _ => {}
                    },
                    Screen::AlwaysOn => match key.code {
                        KeyCode::Char('i') | KeyCode::Char('I') => {
                            match daemon_install(&ui.bot_name) {
                                Ok(r) => ui.show_result(r),
                                Err(e) => ui.show_result(format!("Could not turn it on:\n{e}")),
                            }
                        }
                        KeyCode::Char('u') | KeyCode::Char('U') => {
                            ui.show_result(daemon_uninstall(&ui.bot_name))
                        }
                        KeyCode::Char('r') | KeyCode::Char('R') => ui.open_always(),
                        KeyCode::Esc => ui.screen = Screen::Menu,
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        _ => {}
                    },
                    Screen::ToolsConns => match key.code {
                        KeyCode::Up => ui.gen_conn_idx = ui.gen_conn_idx.saturating_sub(1),
                        KeyCode::Down => {
                            ui.gen_conn_idx =
                                (ui.gen_conn_idx + 1).min(ui.gen_conns.len().saturating_sub(1))
                        }
                        KeyCode::Enter => ui.open_tools_list(),
                        KeyCode::Home => ui.screen = Screen::Menu,
                        KeyCode::Esc => ui.screen = Screen::Menu,
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        _ => {}
                    },
                    Screen::ToolsList => match key.code {
                        KeyCode::Up => ui.gen_idx = ui.gen_idx.saturating_sub(1),
                        KeyCode::Down => {
                            ui.gen_idx = (ui.gen_idx + 1).min(ui.gen_tools.len().saturating_sub(1))
                        }
                        KeyCode::Enter => ui.start_generic_form(),
                        KeyCode::Home => ui.screen = Screen::Menu,
                        KeyCode::Esc => ui.screen = Screen::ToolsConns,
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        _ => {}
                    },
                    Screen::GenericForm => match key.code {
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            ui.insert("\n")
                        }
                        KeyCode::Enter => ui.submit_generic(),
                        KeyCode::Backspace => ui.backspace(),
                        KeyCode::Left => {
                            if ui.cursor > 0 {
                                ui.cursor -= 1;
                            }
                        }
                        KeyCode::Right => {
                            if ui.cursor < ui.input.chars().count() {
                                ui.cursor += 1;
                            }
                        }
                        KeyCode::Char(c) => {
                            let s = c.to_string();
                            ui.insert(&s);
                        }
                        KeyCode::Esc => ui.screen = Screen::ToolsList,
                        _ => {}
                    },
                    Screen::GenericPreview => match key.code {
                        KeyCode::Enter => ui.call_generic(),
                        KeyCode::Home => ui.screen = Screen::Menu,
                        KeyCode::Esc => ui.screen = Screen::ToolsList,
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        _ => {}
                    },
                    Screen::Working => match key.code {
                        KeyCode::Esc | KeyCode::Home => {
                            ui.job_rx = None;
                            ui.screen = Screen::Menu;
                            ui.status = "Back. The job may still finish behind the scenes.".into();
                        }
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        _ => {}
                    },
                    Screen::Result => match key.code {
                        KeyCode::Home => ui.screen = Screen::Menu,
                        KeyCode::Up => ui.scroll = ui.scroll.saturating_sub(1),
                        KeyCode::Down => ui.scroll = ui.scroll.saturating_add(1),
                        KeyCode::PageUp => ui.scroll = ui.scroll.saturating_sub(8),
                        KeyCode::PageDown => ui.scroll = ui.scroll.saturating_add(8),
                        KeyCode::Esc | KeyCode::Enter => ui.screen = Screen::Menu,
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        _ => {}
                    },
                }
            }
        }
        Ok(())
    })();
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        crossterm::event::DisableBracketedPaste
    )?;
    terminal.show_cursor()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generic_form_schema_works() {
        let tool = serde_json::json!({"name":"audio-create","inputSchema":{"type":"object","properties":{"title":{"type":"string","description":"Song title"},"count":{"type":"integer"},"loud":{"type":"boolean"}},"required":["title"]}});
        let props = schema_props(&tool);
        assert_eq!(props[0].name, "title");
        assert!(props[0].required);
        assert_eq!(parse_typed_value("3", "integer"), serde_json::json!(3));
        assert_eq!(parse_typed_value("yes", "boolean"), serde_json::json!(true));
        assert_eq!(
            parse_typed_value("a,b", "array"),
            serde_json::json!(["a", "b"])
        );
    }
    #[test]
    fn library_parse_works() {
        let text = "{\"items\":[{\"id\":\"a1\",\"title\":\"Robot Song\",\"status\":\"complete\"},{\"id\":\"b2\",\"name\":\"Second\",\"status\":\"streaming\"}]}";
        let songs = parse_library(text);
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].title, "Robot Song");
        assert_eq!(songs[1].id, "b2");
        assert!(parse_library("not json").is_empty());
    }
}
