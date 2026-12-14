//! MCPrs GUI (egui, Forge-style): a bot is a total package — open the
//! app, see every bot in its own color, retune what it does today
//! (identity, daily focus, topics, schedules, approval), save, and the
//! daemon carries on. All long work runs on worker threads returning
//! generation-tagged messages; the UI never blocks on MCP.
use chrono::{Datelike as _, NaiveDate, TimeZone as _};
use egui::{Color32, Context, RichText, ScrollArea};
use std::collections::HashMap;
use std::error::Error;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};

use crate::{
    bot_color_hex, bots, engine, hex_to_rgb, home, load, load_settings, oauth, provider_config,
    routine_hash, save, save_settings, Bot, Conn, Routine, Settings, Step, BOT_COLORS,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Overview,
    Ask,
    Tasks,
    Connections,
    Tools,
    Songs,
    Routines,
    Runs,
    Calendar,
    Setup,
    AddSite,
    AlwaysOn,
    Settings,
    Help,
}

enum JobMsg {
    AskPreview(String),
    AskRun(String),
    TestConn(String, String),
    ToolsList(String, Result<Vec<serde_json::Value>, String>),
    CallResult(String),
    SongCreate(String),
    SongLibrary(Result<Vec<crate::tools::SongItem>, String>),
    SongAction(String),
    RoutineRun(String, String),
    DaemonStatus(String),
    Models(Result<Vec<grok_shared::provider::LocalModel>, String>),
    SiteAnalyzed(String, Option<SiteDraft>),
    SiteResearched(String, Option<String>, Option<String>, String),
    PresetVerified(String),
    LoginDone(String, String, String),
    TaskDone(String),
    SongPlay(String),
    Progress(String),
    ModelPullDone(String),
}

#[derive(Clone)]
struct SiteDraft {
    auth: String,
    scopes: String,
    report: String,
    kind: String,
    reachable: bool,
    guessed: bool,
}

struct Job {
    gen: u64,
    label: String,
    rx: Receiver<(u64, JobMsg)>,
}

pub struct McprsApp {
    bots: Vec<Bot>,
    selected_bot: String,
    screen: Screen,
    status: String,
    error: String,
    job: Option<Job>,
    generation: u64,

    // bot package editors
    edit_display: String,
    edit_icon: String,
    edit_tagline: String,
    edit_prompt: String,
    edit_focus: String,
    edit_color: String,
    edit_topics: Vec<String>,
    new_topic: String,
    new_bot_name: String,

    // ask
    ask_input: String,
    ask_preview: String,
    ask_chat: Vec<(String, String)>,

    // connections
    conn_tests: HashMap<String, String>,
    add_name: String,
    add_kind: String,
    add_url: String,
    add_command: String,
    add_auth: String,
    add_token_env: String,
    add_client_id: String,
    add_client_secret_env: String,
    add_env_names: String,
    editing_conn: String,
    conn_delete_confirm: String,
    pending_preset: String,
    preset_report: String,
    wiz_remove_confirm: String,
    last_screen: Screen,
    bot_delete_confirm: bool,
    models_checked: bool,
    models_requested: bool,
    checklist_dismissed: bool,
    pull_cancel: std::sync::Arc<AtomicBool>,
    cal_year: i32,
    cal_month: u32,
    cal_selected: String,
    setup_step: usize,
    set_notifications: bool,
    set_theme: String,
    set_font_scale: f32,
    set_feed: bool,
    set_feed_port: String,
    state_import_path: String,

    // tools
    tools_conn: String,
    tools_list: Vec<serde_json::Value>,
    tools_search: String,
    tool_idx: Option<usize>,
    form_values: HashMap<String, String>,
    form_output: String,

    // songs
    song_desc: String,
    song_title: String,
    song_style: String,
    song_lyrics: String,
    song_publish: bool,
    song_instrumental: bool,
    songs: Vec<crate::tools::SongItem>,
    song_output: String,
    first_move_done: bool,

    // tasks
    tasks_vec: Vec<crate::tasks::Task>,
    selected_task: String,
    task_title: String,
    task_kind: String,
    task_instructions: String,
    task_research: bool,
    task_due: String,
    task_delete_confirm: bool,

    // routines
    routines: Vec<Routine>,
    runs: Vec<engine::RunRecord>,
    selected_routine: String,
    expanded_run: String,
    sched_kind: String,
    sched_at: String,
    sched_every: String,
    sched_weekdays: String,
    sched_cron: String,
    step_conn: String,
    step_tool: String,
    step_args: String,
    llm_id: String,
    llm_prompt: String,
    llm_output: String,
    routine_output: String,
    new_routine_name: String,

    // add site
    site_name: String,
    site_transport: String,
    site_mcp: String,
    site_docs: String,
    site_report: String,
    site_draft: Option<SiteDraft>,

    // settings
    set_kind: String,
    set_host: String,
    set_base: String,
    set_model: String,
    set_key_env: String,
    ollama_models: Vec<grok_shared::provider::LocalModel>,
    effective_provider: String,

    // always-on
    daemon_text: String,
    daemon_confirm: bool,
}

fn c32_of_hex(hex: &str) -> Color32 {
    let (r, g, b) = hex_to_rgb(hex);
    Color32::from_rgb(r, g, b)
}

fn dim(c: Color32, f: f32) -> Color32 {
    Color32::from_rgb(
        (c.r() as f32 * f) as u8,
        (c.g() as f32 * f) as u8,
        (c.b() as f32 * f) as u8,
    )
}

impl McprsApp {
    fn new(_cc: &eframe::CreationContext<'_>, initial_bot: Option<String>) -> Self {
        let bots = bots();
        let settings = load_settings();
        let selected_bot = initial_bot
            .filter(|n| bots.iter().any(|b| &b.name == n))
            .or_else(|| {
                if !settings.default_bot.is_empty()
                    && bots.iter().any(|b| b.name == settings.default_bot)
                {
                    Some(settings.default_bot.clone())
                } else {
                    bots.first().map(|b| b.name.clone())
                }
            })
            .unwrap_or_default();
        apply_appearance(&_cc.egui_ctx, &settings.theme, settings.font_scale);
        let initial_screen = match std::env::var("MCPRS_SCREEN").ok().as_deref() {
            Some("ask") => Screen::Ask,
            Some("tasks") => Screen::Tasks,
            Some("connections") => Screen::Connections,
            Some("tools") => Screen::Tools,
            Some("songs") => Screen::Songs,
            Some("routines") => Screen::Routines,
            Some("runs") => Screen::Runs,
            Some("calendar") => Screen::Calendar,
            Some("setup") => Screen::Setup,
            Some("always") => Screen::AlwaysOn,
            Some("settings") => Screen::Settings,
            Some("help") => Screen::Help,
            _ => Screen::Overview,
        };
        let initial_screen = if matches!(initial_screen, Screen::Overview) && bots.is_empty() {
            Screen::Setup
        } else {
            initial_screen
        };
        let mut app = Self {
            bots,
            selected_bot,
            screen: initial_screen,
            status: "Open a bot package, retune it, save — the daemon picks changes up on its next tick.".into(),
            error: String::new(),
            job: None,
            generation: 0,
            edit_display: String::new(),
            edit_icon: String::new(),
            edit_tagline: String::new(),
            edit_prompt: String::new(),
            edit_focus: String::new(),
            edit_color: String::new(),
            edit_topics: vec![],
            new_topic: String::new(),
            new_bot_name: String::new(),
            ask_input: String::new(),
            ask_preview: String::new(),
            ask_chat: vec![("MCPrs".into(), "Ask me to do a task across this bot's connections. I will show the exact plan first.".into())],
            conn_tests: HashMap::new(),
            add_name: String::new(),
            add_kind: "http".into(),
            add_url: String::new(),
            add_command: String::new(),
            add_auth: "oauth".into(),
            add_token_env: String::new(),
            add_client_id: String::new(),
            add_client_secret_env: String::new(),
            add_env_names: String::new(),
            editing_conn: String::new(),
            conn_delete_confirm: String::new(),
            pending_preset: String::new(),
            preset_report: String::new(),
            wiz_remove_confirm: String::new(),
            last_screen: Screen::Overview,
            bot_delete_confirm: false,
            models_checked: false,
            models_requested: false,
            checklist_dismissed: false,
            pull_cancel: std::sync::Arc::new(AtomicBool::new(false)),
            cal_year: crate::engine::now_local().year(),
            cal_month: crate::engine::now_local().month(),
            cal_selected: crate::engine::now_local().format("%Y-%m-%d").to_string(),
            setup_step: 0,
            set_notifications: settings.notifications,
            set_theme: if settings.theme.is_empty() { "dark".into() } else { settings.theme.clone() },
            set_font_scale: if settings.font_scale <= 0.0 { 1.2 } else { settings.font_scale },
            set_feed: settings.calendar_feed,
            set_feed_port: settings.calendar_port.to_string(),
            state_import_path: String::new(),
            tools_conn: String::new(),
            tools_list: vec![],
            tools_search: String::new(),
            tool_idx: None,
            form_values: HashMap::new(),
            form_output: String::new(),
            song_desc: String::new(),
            song_title: String::new(),
            song_style: String::new(),
            song_lyrics: String::new(),
            song_publish: false,
            song_instrumental: false,
            songs: vec![],
            song_output: String::new(),
            first_move_done: false,
            tasks_vec: vec![],
            selected_task: String::new(),
            task_title: String::new(),
            task_kind: "note".into(),
            task_instructions: String::new(),
            task_research: false,
            task_due: String::new(),
            task_delete_confirm: false,
            routines: vec![],
            runs: vec![],
            selected_routine: String::new(),
            expanded_run: String::new(),
            sched_kind: "daily".into(),
            sched_at: "09:00".into(),
            sched_every: "1440".into(),
            sched_weekdays: "0,1,2,3,4".into(),
            sched_cron: "0 9 * * 1-5".into(),
            step_conn: String::new(),
            step_tool: String::new(),
            step_args: "{}".into(),
            llm_id: "draft".into(),
            llm_prompt: String::new(),
            llm_output: String::new(),
            routine_output: String::new(),
            new_routine_name: String::new(),
            site_name: String::new(),
            site_transport: "http".into(),
            site_mcp: String::new(),
            site_docs: String::new(),
            site_report: String::new(),
            site_draft: None,
            set_kind: settings.provider_kind.clone(),
            set_host: settings.provider_host.clone(),
            set_base: settings.provider_base_url.clone(),
            set_model: settings.model.clone(),
            set_key_env: settings.api_key_env.clone(),
            ollama_models: vec![],
            effective_provider: String::new(),
            daemon_text: String::new(),
            daemon_confirm: false,
        };
        app.sync_package_editors();
        app.reload_tasks();
        app.reload_routines();
        app.effective_provider = provider_config().describe();
        if !app.selected_bot.is_empty() {
            app.daemon_text = crate::daemon_status(&app.selected_bot.clone());
        }
        app
    }

    fn bot(&self) -> Option<&Bot> {
        self.bots.iter().find(|b| b.name == self.selected_bot)
    }
    fn bot_color(&self) -> Color32 {
        match self.bot() {
            Some(b) => c32_of_hex(&bot_color_hex(b)),
            None => Color32::from_rgb(59, 130, 246),
        }
    }

    fn sync_package_editors(&mut self) {
        if let Some(b) = self.bot().cloned() {
            self.edit_display = b.display_name.clone();
            self.edit_icon = b.icon.clone();
            self.edit_tagline = b.tagline.clone();
            self.edit_prompt = b.prompt.clone();
            self.edit_focus = b.daily_focus.clone();
            self.edit_color = bot_color_hex(&b);
            self.edit_topics = b.topics.clone();
        }
    }

    fn reload_bots(&mut self) {
        self.bots = bots();
        if !self.bots.iter().any(|b| b.name == self.selected_bot) {
            self.selected_bot = self
                .bots
                .first()
                .map(|b| b.name.clone())
                .unwrap_or_default();
            self.sync_package_editors();
        }
    }

    fn reload_routines(&mut self) {
        let all: Vec<Routine> = load("routines.json");
        self.routines = all
            .into_iter()
            .filter(|r| r.bot == self.selected_bot)
            .collect();
        self.runs = engine::load_runs(&home());
        if self.selected_routine.is_empty() {
            if let Some(first) = self.routines.first() {
                self.selected_routine = first.name.clone();
                self.sync_schedule_editors();
            }
        }
    }

    fn reload_tasks(&mut self) {
        self.tasks_vec = crate::tasks::tasks_for(&self.selected_bot.clone());
        if !self.tasks_vec.iter().any(|t| t.id == self.selected_task) {
            self.selected_task = self
                .tasks_vec
                .iter()
                .next_back()
                .map(|t| t.id.clone())
                .unwrap_or_default();
        }
    }

    fn sync_schedule_editors(&mut self) {
        if let Some(r) = self
            .routines
            .iter()
            .find(|r| r.name == self.selected_routine)
            .cloned()
        {
            if let Some(s) = &r.schedule {
                self.sched_kind = if s.kind.is_empty() {
                    "interval".into()
                } else {
                    s.kind.clone()
                };
                self.sched_at = s.at.clone();
                self.sched_every = s.every_mins.or(r.every_mins).unwrap_or(1440).to_string();
                self.sched_weekdays = s
                    .weekdays
                    .iter()
                    .map(|d| d.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                self.sched_cron = s.expr.clone();
            } else {
                self.sched_kind = "interval".into();
                self.sched_every = r.every_mins.unwrap_or(1440).to_string();
            }
        }
    }

    fn spawn<F>(&mut self, label: &str, work: F)
    where
        F: FnOnce() -> JobMsg + Send + 'static,
    {
        self.generation += 1;
        let gen = self.generation;
        let (tx, rx) = channel::<(u64, JobMsg)>();
        std::thread::spawn(move || {
            let msg = work();
            let _ = tx.send((gen, msg));
        });
        self.job = Some(Job {
            gen,
            label: label.to_string(),
            rx,
        });
        self.error.clear();
    }

    /// Like spawn(), but the worker can stream intermediate Progress
    /// messages (song creation phases, model pull) before its final one.
    fn spawn_streaming<F>(&mut self, label: &str, work: F)
    where
        F: FnOnce(Sender<JobMsg>) + Send + 'static,
    {
        self.generation += 1;
        let gen = self.generation;
        let (tx, rx) = channel::<(u64, JobMsg)>();
        let (ptx, prx) = channel::<JobMsg>();
        std::thread::spawn(move || work(ptx));
        std::thread::spawn(move || {
            for m in prx {
                if tx.send((gen, m)).is_err() {
                    break;
                }
            }
        });
        self.job = Some(Job {
            gen,
            label: label.to_string(),
            rx,
        });
        self.error.clear();
    }

    fn poll_job(&mut self) {
        let mut done: Option<JobMsg> = None;
        if let Some(job) = &self.job {
            match job.rx.try_recv() {
                Ok((gen, msg)) => {
                    if gen == job.gen {
                        done = Some(msg);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.error = "background job ended without a result".into();
                    done = Some(JobMsg::CallResult(String::new()));
                }
            }
        }
        if let Some(msg) = done {
            self.job = None;
            self.handle(msg);
        }
    }

    fn handle(&mut self, msg: JobMsg) {
        match msg {
            JobMsg::Progress(text) => {
                self.status = text;
            }
            JobMsg::ModelPullDone(text) => {
                self.status = text.clone();
                if text.starts_with("Pulled") {
                    let host = self.set_host.clone();
                    self.spawn("Reloading models…", move || {
                        JobMsg::Models(grok_shared::provider::fetch_ollama_models(&host))
                    });
                }
            }
            JobMsg::AskPreview(text) => {
                self.ask_preview = text.clone();
                self.ask_chat.push(("MCPrs (plan)".into(), text));
                self.status = "Plan ready — review it, then Run plan.".into();
            }
            JobMsg::AskRun(text) => {
                self.first_move_done = true;
                self.ask_chat.push(("MCPrs".into(), text));
                self.status = "Done.".into();
            }
            JobMsg::TestConn(name, result) => {
                self.conn_tests.insert(name, result);
            }
            JobMsg::ToolsList(conn, res) => {
                self.tools_conn = conn;
                match res {
                    Ok(tools) => {
                        self.tools_list = tools;
                        self.tool_idx = None;
                        self.form_values.clear();
                        self.status = format!("{} tool(s) loaded.", self.tools_list.len());
                    }
                    Err(e) => self.error = e,
                }
            }
            JobMsg::CallResult(text) => {
                if !text.is_empty() {
                    self.form_output = text;
                }
            }
            JobMsg::SongCreate(text) => {
                let failed = text.starts_with("Suno did not start");
                if !failed {
                    self.first_move_done = true;
                }
                let ids = crate::clip_ids(&text);
                self.song_output = text;
                self.status = if failed {
                    first_line(&self.song_output)
                } else if ids.is_empty() {
                    "✓ Song job finished — output in 🎵 Songs / Step 5 card.".into()
                } else {
                    format!("✓ Song created ({}) — see 🎵 Songs.", ids.join(", "))
                };
                if !failed {
                    // Refresh the library now so the app visibly knows the
                    // song exists (previously it only appeared after a
                    // manual Refresh in Songs).
                    let bname = self.selected_bot.clone();
                    self.spawn("Loading songs…", move || {
                        let res = match crate::find_bot(&bname) {
                            Ok(b) => {
                                let mut held: HashMap<String, crate::mcp::StdioConn> =
                                    HashMap::new();
                                crate::call_tool(
                                    &b,
                                    "suno",
                                    "library-list",
                                    &serde_json::json!({"limit": 30}),
                                    held.get_mut("suno"),
                                )
                                .map(|text| crate::tools::parse_library(&text))
                            }
                            Err(e) => Err(e),
                        };
                        JobMsg::SongLibrary(res)
                    });
                }
            }
            JobMsg::SongLibrary(res) => match res {
                Ok(list) => {
                    self.songs = list;
                    if self.songs.is_empty() {
                        self.song_output = "No songs came back.".into();
                    }
                }
                Err(e) => self.error = e,
            },
            JobMsg::SongAction(text) => {
                self.song_output = text;
            }
            JobMsg::RoutineRun(name, text) => {
                self.routine_output = format!("[{name}] {text}");
                self.reload_routines();
                self.status = format!("Routine {name} finished (see Run output + Runs).");
            }
            JobMsg::DaemonStatus(text) => {
                self.daemon_text = text;
            }
            JobMsg::SongPlay(url) => {
                if url.is_empty() {
                    self.song_output =
                        "No playable URL came back for that song (Show shows the raw reply)."
                            .into();
                } else {
                    match open_url_os(&url) {
                        Ok(()) => self.status = "Opening song in your browser/player…".into(),
                        Err(e) => self.error = e,
                    }
                }
            }
            JobMsg::Models(res) => {
                self.models_checked = true;
                match res {
                    Ok(models) => {
                        self.ollama_models = models;
                        if let Some(picked) = grok_shared::provider::pick_chat_model(
                            &self.ollama_models,
                            &self.set_model,
                        ) {
                            if self.set_model.is_empty() {
                                self.set_model = picked;
                            }
                        }
                        self.status =
                            format!("{} Ollama model(s) loaded.", self.ollama_models.len());
                    }
                    Err(e) => self.error = e,
                }
            }
            JobMsg::SiteAnalyzed(report, draft) => {
                self.status = first_line(&report);
                self.site_report = report;
                self.site_draft = draft;
            }
            JobMsg::SiteResearched(report, candidate_mcp, candidate_docs, verdict) => {
                self.site_report = report;
                self.site_draft = None;
                self.status = verdict
                    .chars()
                    .take(180)
                    .collect::<String>()
                    .trim()
                    .to_string();
                if let Some(u) = candidate_mcp {
                    self.site_transport = "http".into();
                    self.site_mcp = u;
                }
                if self.site_docs.trim().is_empty() {
                    if let Some(d) = candidate_docs {
                        self.site_docs = d;
                    }
                }
            }
            JobMsg::PresetVerified(text) => {
                self.reload_bots();
                self.status = first_line(&text);
                self.preset_report = text;
            }
            JobMsg::LoginDone(bot_name, conn_name, text) => {
                self.reload_bots();
                self.status = text.clone();
                if !text.starts_with("Sign-in failed") {
                    // Acknowledge + immediately verify the tool list, so
                    // Step 3's chip can go green on its own. Previously a
                    // successful browser sign-in changed nothing on screen.
                    self.spawn_preset_verify(bot_name, conn_name, true);
                }
            }
            JobMsg::TaskDone(text) => {
                self.reload_tasks();
                self.status = text;
            }
        }
    }

    fn toggle_selected_bot_enabled(&mut self) {
        let mut list = bots();
        if let Some(b) = list.iter_mut().find(|b| b.name == self.selected_bot) {
            b.enabled = !b.enabled;
            let resumed = b.enabled;
            let _ = save("bots.json", &list);
            self.reload_bots();
            self.status = if resumed {
                "Bot resumed.".into()
            } else {
                "Bot paused — daemon will skip its routines.".into()
            };
        }
    }

    /// Delete the selected bot + its routines. Caller arms the two-click
    /// confirm (`bot_delete_confirm`) first.
    fn delete_selected_bot(&mut self) {
        let name = self.selected_bot.clone();
        let mut list = bots();
        list.retain(|b| b.name != name);
        let _ = save("bots.json", &list);
        let mut all_routines: Vec<Routine> = load("routines.json");
        all_routines.retain(|r| r.bot != name);
        let _ = save("routines.json", &all_routines);
        self.selected_bot = list.first().map(|b| b.name.clone()).unwrap_or_default();
        self.bot_delete_confirm = false;
        self.selected_routine.clear();
        self.selected_task.clear();
        self.reload_bots();
        self.sync_package_editors();
        self.reload_tasks();
        self.reload_routines();
        self.status = format!("Bot {name} deleted (with its routines).");
    }

    /// Run every currently-due, enabled, approved routine of the selected
    /// bot now (same engine path as Routines → ▶ Run now, sequenced).
    fn spawn_run_due_routines(&mut self) {
        let last_map: HashMap<String, u64> = load("daemon_state.json");
        let now = engine::now_local();
        let due: Vec<Routine> = self
            .routines
            .iter()
            .filter(|r| {
                r.enabled
                    && crate::routine_approved(r)
                    && engine::is_due(
                        r,
                        last_map.get(&r.name).and_then(|e| {
                            chrono::TimeZone::timestamp_opt(&chrono::Local, *e as i64, 0).single()
                        }),
                        now,
                    )
            })
            .cloned()
            .collect();
        if due.is_empty() {
            self.status = "No approved routines are due right now.".into();
            return;
        }
        let bname = self.selected_bot.clone();
        let n = due.len();
        self.spawn("Running due routines…", move || {
            let text = match crate::find_bot(&bname) {
                Ok(bot) => {
                    let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
                    let mut pool: HashMap<String, crate::mcp::HttpConn> = HashMap::new();
                    let mut runtime = engine::Runtime::new(&mut held, &mut pool);
                    let mut llm = |p: &str, m: &str| crate::llm_ask(p, m);
                    let mut out = Vec::new();
                    for rr in &due {
                        let rec = engine::execute(
                            &bot,
                            rr,
                            &mut runtime,
                            engine::RunMode::Live,
                            1,
                            &mut llm,
                        );
                        let _ = engine::append_run(&home(), &rec);
                        out.push(format!(
                            "▶ {} [{}]\n{}",
                            rr.name,
                            rec.status,
                            rec.steps
                                .iter()
                                .map(|s| format!(
                                    "{} {} -> {}",
                                    s.id,
                                    s.label,
                                    if s.ok {
                                        s.output.clone()
                                    } else {
                                        s.error.clone()
                                    }
                                ))
                                .collect::<Vec<_>>()
                                .join("\n")
                        ));
                    }
                    out.join("\n\n")
                }
                Err(e) => e,
            };
            JobMsg::RoutineRun(format!("{n} due routine(s)"), text)
        });
    }

    fn save_package(&mut self) {
        let mut list = bots();
        let Some(b) = list.iter_mut().find(|b| b.name == self.selected_bot) else {
            self.error = "bot vanished — reload".into();
            return;
        };
        b.display_name = self.edit_display.trim().to_string();
        b.icon = self.edit_icon.trim().to_string();
        b.tagline = self.edit_tagline.trim().to_string();
        b.prompt = self.edit_prompt.trim().to_string();
        b.daily_focus = self.edit_focus.trim().to_string();
        b.color = self.edit_color.clone();
        b.topics = self.edit_topics.clone();
        let saved_title = b.title();
        match save("bots.json", &list) {
            Ok(()) => {
                self.status = format!(
                    "Package saved for {} — routines, daemon tick and LLM steps pick this up automatically.",
                    saved_title
                );
                self.reload_bots();
            }
            Err(e) => self.error = e,
        }
    }

    fn save_routines_all(&mut self) {
        let mut all: Vec<Routine> = load("routines.json");
        for r in self.routines.iter() {
            if let Some(existing) = all.iter_mut().find(|x| x.name == r.name && x.bot == r.bot) {
                *existing = r.clone();
            } else {
                all.push(r.clone());
            }
        }
        if let Err(e) = save("routines.json", &all) {
            self.error = e;
        }
    }

    fn selected_routine_mut(&mut self) -> Option<&mut Routine> {
        let name = self.selected_routine.clone();
        self.routines.iter_mut().find(|r| r.name == name)
    }
}

impl eframe::App for McprsApp {
    fn logic(&mut self, context: &Context, _frame: &mut eframe::Frame) {
        if !self.models_requested {
            self.models_requested = true;
            if self.set_kind == "ollama" {
                let host = self.set_host.clone();
                self.spawn("Checking Ollama models…", move || {
                    JobMsg::Models(grok_shared::provider::fetch_ollama_models(&host))
                });
            } else {
                self.models_checked = true;
            }
        }
        // Keyboard shortcuts: Cmd/Ctrl+1..9 jump between sections, Cmd+, = Settings.
        {
            let shortcuts: [(egui::Key, Screen); 9] = [
                (egui::Key::Num1, Screen::Overview),
                (egui::Key::Num2, Screen::Ask),
                (egui::Key::Num3, Screen::Tasks),
                (egui::Key::Num4, Screen::Connections),
                (egui::Key::Num5, Screen::Tools),
                (egui::Key::Num6, Screen::Songs),
                (egui::Key::Num7, Screen::Routines),
                (egui::Key::Num8, Screen::Runs),
                (egui::Key::Num9, Screen::Settings),
            ];
            for (key, scr) in shortcuts {
                if context.input(|i| i.modifiers.command && i.key_pressed(key)) {
                    self.screen = scr;
                }
            }
            if context.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Comma)) {
                self.screen = Screen::Settings;
            }
        }
        self.poll_job();
        if self.job.is_some() {
            context.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Leaving Connections drops its half-finished edit/preset state, so
        // a stale "Editing X…" status never follows the user to other screens.
        if self.screen != self.last_screen {
            if self.screen != Screen::Connections {
                self.editing_conn.clear();
                self.conn_delete_confirm.clear();
                self.pending_preset.clear();
                if self.status.starts_with("Editing ") {
                    self.status.clear();
                }
            }
            self.last_screen = self.screen;
        }
        self.show_top(ui);
        self.show_sidebar(ui);
        egui::Panel::bottom("statusbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                let job_label = self.job.as_ref().map(|j| j.label.clone());
                if let Some(label) = job_label {
                    ui.spinner();
                    ui.label(RichText::new(label).size(14.0));
                    if ui.small_button("✕ Cancel view").clicked() {
                        self.generation += 1;
                        self.job = None;
                        self.pull_cancel.store(true, Ordering::SeqCst);
                        self.status = "Cancelled view — the job is detached and may still finish in the background; its result will be discarded.".into();
                    }
                    ui.separator();
                }
                if !self.error.is_empty() {
                    ui.label(
                        RichText::new(format!("✕ {}", self.error))
                            .size(16.0)
                            .strong()
                            .color(Color32::from_rgb(232, 120, 120)),
                    );
                } else {
                    ui.label(RichText::new(&self.status).size(15.0));
                }
            });
        });
        egui::CentralPanel::default().show(ui, |ui| match self.screen {
            Screen::Overview => self.show_overview(ui),
            Screen::Ask => self.show_ask(ui),
            Screen::Tasks => self.show_tasks(ui),
            Screen::Connections => self.show_connections(ui),
            Screen::Tools => self.show_tools(ui),
            Screen::Songs => self.show_songs(ui),
            Screen::Routines => self.show_routines(ui),
            Screen::Runs => self.show_runs(ui),
            Screen::Calendar => self.show_calendar(ui),
            Screen::Setup => self.show_setup(ui),
            Screen::AddSite => self.show_add_site(ui),
            Screen::AlwaysOn => self.show_always_on(ui),
            Screen::Settings => self.show_settings(ui),
            Screen::Help => self.show_help(ui),
        });
    }
}

impl McprsApp {
    fn show_top(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("mcprs_top").show(ui, |ui| {
            ui.horizontal(|ui| {
                let color = self.bot_color();
                ui.label(RichText::new("MCPrs").strong().size(20.0).color(color));
                ui.label(
                    RichText::new("bots that connect, work, and repeat")
                        .small()
                        .color(Color32::from_rgb(145, 155, 175)),
                );
                ui.separator();
                // Bot package switcher — each bot keeps its color everywhere.
                let mut new_sel = self.selected_bot.clone();
                egui::ComboBox::from_id_salt("bot_picker")
                    .selected_text(match self.bot() {
                        Some(b) => format!("{} {} ({})", b.glyph(), b.title(), b.name),
                        None => "no bot".to_string(),
                    })
                    .show_ui(ui, |ui| {
                        for b in &self.bots {
                            let label = format!("{} {} ({})", b.glyph(), b.title(), b.name);
                            let resp = ui.selectable_value(
                                &mut new_sel,
                                b.name.clone(),
                                RichText::new(label).color(c32_of_hex(&bot_color_hex(b))),
                            );
                            let _ = resp;
                        }
                    });
                if new_sel != self.selected_bot && !new_sel.is_empty() {
                    self.selected_bot = new_sel;
                    self.sync_package_editors();
                    self.selected_routine.clear();
                    self.selected_task.clear();
                    self.reload_tasks();
                    self.reload_routines();
                    self.tools_list.clear();
                    self.conn_tests.clear();
                    self.preset_report.clear();
                    self.daemon_text = crate::daemon_status(&self.selected_bot.clone());
                    // Picking an existing bot from the wizard means "open
                    // it", not "keep building" — land on its package page.
                    if self.screen == Screen::Setup {
                        self.screen = Screen::Overview;
                        self.status = format!(
                            "Opened {} — what it does, ready-to-run routines, always-on and delete are on this page.",
                            self.bot().map(|b| b.title()).unwrap_or_default()
                        );
                    }
                }
                if ui
                    .small_button("🤖 New bot")
                    .on_hover_text("Build a new standalone bot, step by step")
                    .clicked()
                {
                    self.setup_step = 0;
                    self.screen = Screen::Setup;
                }
                ui.separator();
                ui.label(
                    RichText::new(format!("model: {}", self.effective_provider))
                        .small()
                        .color(Color32::from_rgb(145, 155, 175)),
                );
                let daemon_on =
                    self.daemon_text.contains("PID") || self.daemon_text.contains("\"PID\"");
                if ui
                    .button(
                        RichText::new(if daemon_on {
                            "● always-on"
                        } else {
                            "○ always-on"
                        })
                        .color(if daemon_on {
                            Color32::from_rgb(120, 220, 150)
                        } else {
                            Color32::from_rgb(145, 155, 175)
                        }),
                    )
                    .clicked()
                {
                    self.screen = Screen::AlwaysOn;
                }
                if ui.small_button("⚙ Settings").clicked() {
                    self.screen = Screen::Settings;
                }
            });
        });
    }

    fn show_sidebar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("mcprs_nav")
            .default_size(196.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                if let Some(b) = self.bot().cloned() {
                    let color = c32_of_hex(&bot_color_hex(&b));
                    egui::Frame::new()
                        .fill(dim(color, 0.25))
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.label(RichText::new(b.glyph()).size(30.0));
                            ui.label(RichText::new(b.title()).strong().size(17.0).color(color));
                            ui.label(RichText::new(format!("({})", b.name)).small().color(Color32::from_rgb(170, 178, 195)));
                            if !b.tagline.is_empty() {
                                ui.label(RichText::new(&b.tagline).small());
                            }
                            ui.label(
                                RichText::new(if b.enabled { "● working" } else { "⏸ paused" }).small().color(if b.enabled {
                                    Color32::from_rgb(120, 220, 150)
                                } else {
                                    Color32::from_rgb(232, 180, 90)
                                }),
                            );
                        });
                    ui.add_space(8.0);
                }
                let nav: &[(Screen, &str)] = &[
                    (Screen::Setup, "🤖 Build a bot"),
                    (Screen::Overview, "🏠 Bot package / Today"),
                    (Screen::Ask, "💬 Ask the bot"),
                    (Screen::Tasks, "✅ Tasks"),
                    (Screen::Connections, "🔌 Connections"),
                    (Screen::Tools, "🧰 Tools"),
                    (Screen::Songs, "🎵 Songs"),
                    (Screen::Routines, "🔁 Routines"),
                    (Screen::Runs, "▶ Runs"),
                    (Screen::Calendar, "📅 Calendar"),
                    (Screen::AddSite, "➕ Add a site"),
                    (Screen::AlwaysOn, "🗓 Always-on"),
                    (Screen::Settings, "⚙ Settings"),
                    (Screen::Help, "❓ Help"),
                ];
                for (screen, label) in nav {
                    ui.selectable_value(&mut self.screen, *screen, *label);
                }
                ui.add_space(10.0);
                ui.separator();
                ui.label(RichText::new("Open a package, retune the day,\nsave — then close the app.\nThe daemon keeps its job.").small().color(Color32::from_rgb(145, 155, 175)));
            });
    }

    fn show_overview(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(8.0);
            if self.bots.is_empty() {
                ui.heading("Welcome to MCPrs");
                ui.label("Create your first bot package. A bot = identity + connections + a model + daily routines.");
                ui.horizontal(|ui| {
                    ui.label("Bot id (short, no spaces):");
                    ui.add(egui::TextEdit::singleline(&mut self.new_bot_name).desired_width(180.0));
                    if ui.button("Create bot").clicked() {
                        let name = self.new_bot_name.trim().to_string();
                        if name.is_empty() || name.contains(char::is_whitespace) {
                            self.error = "bot id must be one short word, e.g. demo".into();
                        } else {
                            let mut list = bots();
                            if list.iter().any(|b| b.name == name) {
                                self.error = format!("bot {name} already exists");
                            } else {
                                let b = Bot {
                                    name: name.clone(),
                                    display_name: name.clone(),
                                    icon: "🤖".into(),
                                    color: crate::BOT_COLORS[crate::bot_color_index(&name)]
                                        .to_string(),
                                    ..Default::default()
                                };
                                list.push(b);
                                match save("bots.json", &list) {
                                    Ok(()) => {
                                        self.selected_bot = name;
                                        self.reload_bots();
                                        self.sync_package_editors();
                                        self.status = "Bot created. Add the built-in cofi connection next (Connections → Add).".into();
                                    }
                                    Err(e) => self.error = e,
                                }
                            }
                        }
                    }
                });
                if ui.button(RichText::new("🤖 Build a bot step by step instead").strong()).clicked() {
                    self.setup_step = 0;
                    self.screen = Screen::Setup;
                }
                return;
            }
            let Some(bot) = self.bot().cloned() else {
                ui.label("Select a bot package above.");
                return;
            };
            let color = c32_of_hex(&bot_color_hex(&bot));
            // First-run checklist: the shortest path to a first success.
            if !self.checklist_dismissed {
                let step_model = if self.set_kind != "ollama" {
                    true
                } else if !self.models_checked {
                    false
                } else {
                    !self.ollama_models.is_empty()
                };
                let model_note = if self.set_kind != "ollama" {
                    "hosted model configured in Settings".to_string()
                } else if !self.models_checked {
                    "checking Ollama…".to_string()
                } else if self.ollama_models.is_empty() {
                    "no models found — in a terminal: ollama pull qwen3:8b (tool-capable)".to_string()
                } else {
                    format!("{} model(s) available — effective: {}", self.ollama_models.len(), self.effective_provider)
                };
                let step_conn = bot.connections.iter().any(|c| c.tool_cache.is_some())
                    || self.conn_tests.values().any(|v| v.starts_with("ok"));
                let step_task = self.tasks_vec.iter().any(|t| t.status == "done");
                let all_done = step_model && step_conn && step_task;
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    if all_done {
                        ui.label(RichText::new("✅ All set — this bot is ready.").strong().color(Color32::from_rgb(120, 220, 150)));
                        if ui.small_button("Dismiss").clicked() {
                            self.checklist_dismissed = true;
                        }
                    } else {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("🚀 Building a bot? It's step-by-step — this checklist is the same path.").strong());
                            if ui.small_button("🤖 Build a bot").clicked() {
                                self.screen = Screen::Setup;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("✓").color(Color32::from_rgb(120, 220, 150)).strong());
                            ui.vertical(|ui| {
                                ui.label("Bot package created");
                                ui.label(RichText::new(&bot.name).small().color(Color32::from_rgb(145, 155, 175)));
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(if step_model { "✓" } else { "○" }).color(if step_model { Color32::from_rgb(120, 220, 150) } else { Color32::from_rgb(145, 155, 175) }).strong());
                            ui.vertical(|ui| {
                                ui.label("Model ready");
                                ui.label(RichText::new(&model_note).small().color(Color32::from_rgb(145, 155, 175)));
                            });
                            if !step_model && ui.button("Open Settings").clicked() {
                                self.screen = Screen::Settings;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(if step_conn { "✓" } else { "○" }).color(if step_conn { Color32::from_rgb(120, 220, 150) } else { Color32::from_rgb(145, 155, 175) }).strong());
                            ui.vertical(|ui| {
                                ui.label("Connection tested");
                                ui.label(RichText::new(if step_conn { "tools cached — Ask/Tools will be instant" } else { "Connections → Popular presets (one click), then Test" }).small().color(Color32::from_rgb(145, 155, 175)));
                            });
                            if !step_conn && ui.button("Open Connections").clicked() {
                                self.screen = Screen::Connections;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(if step_task { "✓" } else { "○" }).color(if step_task { Color32::from_rgb(120, 220, 150) } else { Color32::from_rgb(145, 155, 175) }).strong());
                            ui.vertical(|ui| {
                                ui.label("First task drafted (no account needed)");
                                ui.label(RichText::new(if step_task { "draft saved — share it with ⬆" } else { "Tasks → write a title + instructions → 🤖 Draft it" }).small().color(Color32::from_rgb(145, 155, 175)));
                            });
                            if !step_task && ui.button("Open Tasks").clicked() {
                                self.screen = Screen::Tasks;
                            }
                        });
                    }
                });
                ui.add_space(8.0);
            }
            // Header band in the bot's color.
            egui::Frame::new()
                .fill(dim(color, 0.22))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{} ", bot.glyph())).size(36.0));
                        ui.vertical(|ui| {
                            ui.label(RichText::new(bot.title()).strong().size(26.0).color(color));
                            ui.label(format!("id: {} · {} connection(s) · {} routine(s)", bot.name, bot.connections.len(), self.routines.len()));
                            if !bot.tagline.is_empty() {
                                ui.label(RichText::new(&bot.tagline).italics());
                            }
                        });
                    });
                });
            // Ready-to-run card: opening an existing bot lands here — what
            // it does, routines ready to run now, auto-run (always-on),
            // pause/resume, delete — without hunting through the form.
            egui::Frame::group(ui.style()).show(ui, |ui| {
                let what = if !bot.prompt.trim().is_empty() {
                    bot.prompt.trim().to_string()
                } else if !bot.tagline.trim().is_empty() {
                    bot.tagline.trim().to_string()
                } else if !bot.daily_focus.trim().is_empty() {
                    bot.daily_focus.trim().to_string()
                } else {
                    "No system prompt yet — set one in the package form below.".to_string()
                };
                ui.label(RichText::new(format!(
                    "What it does: {}",
                    what.chars().take(180).collect::<String>()
                )).strong());
                let last_map: HashMap<String, u64> = load("daemon_state.json");
                let now_dt = engine::now_local();
                let due_n = self
                    .routines
                    .iter()
                    .filter(|r| {
                        r.enabled
                            && crate::routine_approved(r)
                            && engine::is_due(
                                r,
                                last_map.get(&r.name).and_then(|e| {
                                    chrono::TimeZone::timestamp_opt(
                                        &chrono::Local,
                                        *e as i64,
                                        0,
                                    )
                                    .single()
                                }),
                                now_dt,
                            )
                    })
                    .count();
                let daemon_on = self.daemon_text.contains("\"PID\"");
                ui.horizontal(|ui| {
                    let run_label = if due_n > 0 {
                        format!("▶ Run due routines now ({due_n} due)")
                    } else {
                        "▶ Run due routines now (none due)".to_string()
                    };
                    if ui
                        .add_enabled(
                            due_n > 0,
                            egui::Button::new(RichText::new(run_label).strong()),
                        )
                        .clicked()
                    {
                        self.spawn_run_due_routines();
                    }
                    if ui
                        .button(if daemon_on {
                            "🗓 Always-on ● on"
                        } else {
                            "🗓 Always-on ○ off"
                        })
                        .clicked()
                    {
                        self.screen = Screen::AlwaysOn;
                    }
                    if ui
                        .button(if bot.enabled {
                            "⏸ Pause bot"
                        } else {
                            "▶ Resume bot"
                        })
                        .clicked()
                    {
                        self.toggle_selected_bot_enabled();
                    }
                    if ui
                        .button(if self.bot_delete_confirm {
                            "⚠ Sure — delete this bot + its routines?"
                        } else {
                            "🗑 Delete bot…"
                        })
                        .clicked()
                    {
                        if self.bot_delete_confirm {
                            self.delete_selected_bot();
                        } else {
                            self.bot_delete_confirm = true;
                        }
                    }
                });
            });
            ui.add_space(10.0);
            ui.heading("Bot package — identity & color");
            ui.horizontal(|ui| {
                // color swatches
                for hex in BOT_COLORS.iter() {
                    let c = c32_of_hex(hex);
                    let selected = self.edit_color.eq_ignore_ascii_case(hex);
                    let btn = egui::Button::new(RichText::new("■").color(c).size(22.0)).fill(if selected { dim(c, 0.4) } else { Color32::TRANSPARENT });
                    if ui.add(btn).on_hover_text(*hex).clicked() {
                        self.edit_color = (*hex).to_string();
                    }
                }
                let (r, g, b) = hex_to_rgb(&self.edit_color);
                let mut rgb = [r, g, b];
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    self.edit_color = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                }
                ui.label(&self.edit_color);
            });
            egui::Grid::new("pkg_grid").num_columns(2).show(ui, |ui| {
                ui.label("Display name:");
                ui.add(egui::TextEdit::singleline(&mut self.edit_display).desired_width(240.0));
                ui.end_row();
                ui.label("Icon (one emoji):");
                ui.add(egui::TextEdit::singleline(&mut self.edit_icon).desired_width(60.0));
                ui.end_row();
                ui.label("Tagline:");
                ui.add(egui::TextEdit::singleline(&mut self.edit_tagline).desired_width(320.0));
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.heading("What this bot does — every day");
            ui.label(RichText::new("System prompt (who it is):").small().color(Color32::from_rgb(145, 155, 175)));
            ui.add(egui::TextEdit::multiline(&mut self.edit_prompt).desired_rows(2).desired_width(f32::INFINITY));
            ui.label(RichText::new("Daily focus (retune any morning; LLM steps read {{bot.daily_focus}}):").small().color(Color32::from_rgb(145, 155, 175)));
            ui.add(egui::TextEdit::multiline(&mut self.edit_focus).desired_rows(3).desired_width(f32::INFINITY));
            ui.label("Rotating topics (today's pick is highlighted):");
            let topics_snapshot = self.edit_topics.clone();
            let today_topic = engine::rotating_topic(&topics_snapshot, engine::now_local().format("%j").to_string().parse::<u32>().unwrap_or(0));
            let mut remove_topic: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                for (i, t) in topics_snapshot.iter().enumerate() {
                    let is_today = t == &today_topic && !today_topic.is_empty();
                    let text = if is_today { format!("★ today: {t}") } else { t.clone() };
                    let txt = if is_today {
                        RichText::new(text).strong().color(color)
                    } else {
                        RichText::new(text)
                    };
                    ui.label(txt);
                    if ui.small_button("✕").clicked() {
                        remove_topic = Some(i);
                    }
                }
            });
            if let Some(i) = remove_topic {
                if i < self.edit_topics.len() {
                    self.edit_topics.remove(i);
                }
            }
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.new_topic).hint_text("new topic…").desired_width(260.0));
                if ui.button("＋ topic").clicked() && !self.new_topic.trim().is_empty() {
                    let t = self.new_topic.trim().to_string();
                    if !self.edit_topics.contains(&t) {
                        self.edit_topics.push(t);
                    }
                    self.new_topic.clear();
                }
            });
            ui.add_space(6.0);
            let pkg_dirty = self.edit_display != bot.display_name
                || self.edit_icon != bot.icon
                || self.edit_tagline != bot.tagline
                || self.edit_prompt != bot.prompt
                || self.edit_focus != bot.daily_focus
                || crate::hex_to_rgb(&self.edit_color) != crate::hex_to_rgb(&bot_color_hex(&bot))
                || self.edit_topics != bot.topics;
            ui.horizontal(|ui| {
                if ui.button(RichText::new("💾 Save package").strong()).clicked() {
                    self.save_package();
                }
                if pkg_dirty {
                    ui.label(RichText::new("● unsaved changes").color(Color32::from_rgb(232, 180, 90)));
                }
                if ui.button("⬇ Export bot package").clicked() {
                    let path = home().join("exports").join(format!("{}.json", bot.name));
                    let write_res = std::fs::create_dir_all(path.parent().unwrap_or(&home()))
                        .map_err(|e| e.to_string())
                        .and_then(|_| {
                            {
                                let routines: Vec<Routine> = load::<Vec<Routine>>("routines.json")
                                    .into_iter()
                                    .filter(|r| r.bot == bot.name)
                                    .collect();
                                let bundle = serde_json::json!({"mcprs_export_version": 1, "bot": bot, "routines": routines});
                                std::fs::write(&path, serde_json::to_string_pretty(&bundle).unwrap_or_default())
                            }
                                .map_err(|e| e.to_string())
                        });
                    match write_res {
                        Ok(()) => self.status = format!("Bot package exported → {}. Import with: mcprs bot import {}", path.display(), path.display()),
                        Err(e) => self.error = e,
                    }
                }
                let paused = !bot.enabled;
                if ui.button(if paused { "▶ Resume bot (daemon may work)" } else { "⏸ Pause bot (daemon stands down)" }).clicked() {
                    self.toggle_selected_bot_enabled();
                }
            });

            ui.horizontal(|ui| {
                if ui.button(if self.bot_delete_confirm { "⚠ Sure — delete this bot + its routines?" } else { "Delete bot…" }).clicked() {
                    if self.bot_delete_confirm {
                        self.delete_selected_bot();
                    } else {
                        self.bot_delete_confirm = true;
                    }
                }
            });

            ui.add_space(12.0);
            ui.heading(format!("Today — {} ({})", engine::now_local().format("%Y-%m-%d %a"), bot.title()));
            if !bot.daily_focus.is_empty() {
                ui.label(RichText::new(format!("Focus: {}", bot.daily_focus)).color(color));
            }
            if !today_topic.is_empty() {
                ui.label(format!("Today's topic: {today_topic}"));
            }
            let last_map: HashMap<String, u64> = load("daemon_state.json");
            if self.routines.is_empty() {
                ui.label("No routines for this bot yet — Routines → New routine (or a template in the editor).");
            } else {
                let today = engine::now_local().date_naive();
                let now = engine::now_local();
                let mut due_today: Vec<(&Routine, chrono::DateTime<chrono::Local>)> = Vec::new();
                let mut earliest: Option<(String, String)> = None;
                for r in &self.routines {
                    if !r.enabled {
                        continue;
                    }
                    let last_dt = last_map.get(&r.name).and_then(|e| chrono::TimeZone::timestamp_opt(&chrono::Local, *e as i64, 0).single());
                    let next_dt = engine::next_run(r, last_dt, now);
                    let is_today = engine::is_due(r, last_dt, now)
                        || next_dt.map(|d| d.date_naive() == today).unwrap_or(false);
                    if is_today {
                        if let Some(d) = next_dt {
                            due_today.push((r, d));
                        }
                    } else if let Some(d) = next_dt {
                        let label = d.format("%a %m-%d %H:%M").to_string();
                        let replace = match &earliest {
                            None => true,
                            Some((_, cur)) => label < *cur,
                        };
                        if replace {
                            earliest = Some((r.name.clone(), label));
                        }
                    }
                }
                if due_today.is_empty() {
                    let next_txt = match &earliest {
                        Some((n, when)) => format!(" Next up: {n} ({when})."),
                        None => String::new(),
                    };
                    ui.label(format!("No routines due today.{next_txt} Full list in 🔁 Routines."));
                } else {
                    let bot_hex = bot_color_hex(&bot);
                    for (r, next_dt) in &due_today {
                        let rc = c32_of_hex(if r.color.is_empty() { &bot_hex } else { &r.color });
                        let next = next_dt.format("%H:%M").to_string();
                        let approved = crate::routine_approved(r);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("●").color(rc).size(16.0));
                            ui.label(RichText::new(&r.name).strong());
                            ui.label(engine::describe_schedule(r));
                            ui.label(format!("next: {next}"));
                            ui.label(
                                RichText::new(if approved { "✓ approved" } else { "⚠ needs review" })
                                    .small()
                                    .color(if approved { Color32::from_rgb(120, 220, 150) } else { Color32::from_rgb(232, 180, 90) }),
                            );
                        });
                    }
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("⬇ Export .ics calendar").clicked() {
                    let routines: Vec<Routine> = load("routines.json");
                    let runs = engine::load_runs(&home());
                    let ics = engine::render_ics(&bot, &routines, &runs, engine::now_local());
                    let path = home().join(format!("mcprs-{}.ics", bot.name));
                    match std::fs::write(&path, &ics) {
                        Ok(()) => {
                            self.status = format!(
                                "Calendar written: {} — tap/import it once on iOS/Android/Windows (see docs/PRESETS_AND_CALENDAR.md).",
                                path.display()
                            );
                        }
                        Err(e) => self.error = format!("{e}"),
                    }
                }
                ui.label(RichText::new("routines as recurring events + recent runs; import once on your phone/desktop").small().color(Color32::from_rgb(145, 155, 175)));
            });
            ui.label("Connections:");
            for c in &bot.connections {
                let test = self.conn_tests.get(&c.name).cloned().unwrap_or_else(|| "not tested this session".into());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(color));
                    ui.label(RichText::new(&c.name).strong());
                    ui.label(format!("{} · {} · {}", c.kind, if c.auth.is_empty() { "no login" } else { &c.auth }, test));
                });
            }
        });
    }

    fn show_tasks(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("✅ Tasks — draft anything, send it anywhere");
            ui.label("The bot drafts it (your local/hosted model, plus web + notes research if ticked). Then you copy, print, email or post it from the ⬆ share button — no platform OAuth needed.");
            if self.selected_bot.is_empty() {
                ui.label("Create or pick a bot package first (🏠 Bot package).");
                return;
            }
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.task_title).hint_text("Task title, e.g. Email Ana about the launch").desired_width(280.0));
                egui::ComboBox::from_id_salt("task_kind")
                    .selected_text(self.task_kind.clone())
                    .show_ui(ui, |ui| {
                        for k in crate::tasks::KINDS {
                            ui.selectable_value(&mut self.task_kind, k.to_string(), format!("{} {}", kind_icon(k), k));
                        }
                    });
                ui.add(egui::TextEdit::singleline(&mut self.task_due).hint_text("due YYYY-MM-DD").desired_width(120.0));
                ui.checkbox(&mut self.task_research, "research the web first");
            });
            ui.add(
                egui::TextEdit::multiline(&mut self.task_instructions)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text("Instructions: who it's for, tone, facts to include, length…"),
            );
            if ui.button(RichText::new("＋ Add task").strong()).clicked() {
                let title = self.task_title.trim().to_string();
                if title.is_empty() {
                    self.error = "task needs a title".into();
                } else {
                    match crate::tasks::create_task(
                        &self.selected_bot.clone(),
                        &title,
                        &self.task_kind.clone(),
                        self.task_instructions.trim(),
                        self.task_research,
                        self.task_due.trim(),
                    ) {
                        Ok(task) => {
                            self.selected_task = task.id.clone();
                            self.task_title.clear();
                            self.task_instructions.clear();
                            self.task_due.clear();
                            self.task_delete_confirm = false;
                            self.reload_tasks();
                            self.status = format!("Task “{title}” created — press Draft it when ready.");
                        }
                        Err(e) => self.error = e,
                    }
                }
            }
            ui.separator();
            let mut select: Option<String> = None;
            if self.tasks_vec.is_empty() {
                ui.label("No tasks for this bot yet. Add one above — no account or connection needed to draft.");
            }
            for task in &self.tasks_vec {
                let dot = match task.status.as_str() {
                    "done" => Color32::from_rgb(120, 220, 150),
                    "doing" => Color32::from_rgb(232, 180, 90),
                    "failed" => Color32::from_rgb(232, 120, 120),
                    _ => Color32::from_rgb(145, 155, 175),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(dot));
                    ui.label(kind_icon(&task.kind));
                    if ui
                        .selectable_label(self.selected_task == task.id, RichText::new(&task.title).strong())
                        .clicked()
                    {
                        select = Some(task.id.clone());
                    }
                    ui.label(RichText::new(format!("[{}]", task.status)).small().color(Color32::from_rgb(145, 155, 175)));
                    if !task.due.is_empty() {
                        ui.label(RichText::new(format!("due {}", task.due)).small());
                    }
                });
            }
            if let Some(id) = select {
                self.selected_task = id;
                self.task_delete_confirm = false;
            }
            let Some(task) = self.tasks_vec.iter().find(|t| t.id == self.selected_task).cloned() else {
                return;
            };
            ui.separator();
            ui.label(RichText::new(format!("{} {}", kind_icon(&task.kind), task.title)).strong().size(17.0));
            ui.label(format!("status: {} · created {} · due: {}", task.status, task.created_at, if task.due.is_empty() { "—" } else { &task.due }));
            if !task.instructions.is_empty() {
                ui.label(RichText::new(format!("“{}”", task.instructions)).italics().color(Color32::from_rgb(170, 178, 195)));
            }
            if !task.sources.is_empty() {
                ui.label(RichText::new(format!("sources: {}", task.sources.join("; "))).small().color(Color32::from_rgb(145, 155, 175)));
            }
            ui.horizontal(|ui| {
                let tid = task.id.clone();
                if ui.button(RichText::new("🤖 Draft it").strong()).clicked() {
                    self.spawn("Drafting…", move || match crate::tasks::execute_task(&tid) {
                        Ok(done) => JobMsg::TaskDone(format!(
                            "Drafted “{}” [{}] — {} chars. Use ⬆ Share / send… to copy, print, email or save it.",
                            done.title,
                            done.status,
                            done.result.chars().count()
                        )),
                        Err(e) => JobMsg::TaskDone(format!("Drafting failed: {e}")),
                    });
                }
                let tid2 = task.id.clone();
                let is_done = task.status == "done";
                if ui.button(if is_done { "↩ Mark todo" } else { "✔ Mark done" }).clicked() {
                    if let Some(t) = self.tasks_vec.iter_mut().find(|t| t.id == tid2) {
                        t.status = if is_done { "todo".into() } else { "done".into() };
                        let updated = t.clone();
                        let _ = crate::tasks::upsert_task(&updated);
                    }
                    self.status = "Task status saved.".into();
                }
                if ui.button(if self.task_delete_confirm { "⚠ Sure — delete?" } else { "Delete" }).clicked() {
                    if self.task_delete_confirm {
                        let _ = crate::tasks::delete_task(&tid2);
                        self.selected_task.clear();
                        self.task_delete_confirm = false;
                        self.reload_tasks();
                        self.status = "Task deleted.".into();
                    } else {
                        self.task_delete_confirm = true;
                    }
                }
            });
            if task.result.trim().is_empty() {
                ui.label("No draft yet — press 🤖 Draft it.");
                return;
            }
            ui.separator();
            // ---- share / send row (the up-arrow button) ----
            let result_clone = task.result.clone();
            let title_clone = task.title.clone();
            let task_forid = task.id.clone();
            let mut share_note: Option<String> = None;
            ui.horizontal(|ui| {
                ui.menu_button("⬆ Share / send…", |ui| {
                    if ui.button("📋 Copy markdown").clicked() {
                        ui.ctx().copy_text(result_clone.clone());
                        share_note = Some("Copied markdown to clipboard — paste anywhere.".into());
                    }
                    if ui.button("📋 Copy HTML (formatted)").clicked() {
                        ui.ctx().copy_text(crate::docs::markdown_to_html(&title_clone, &result_clone));
                        share_note = Some("Copied formatted HTML to clipboard.".into());
                    }
                    ui.separator();
                    for fmt in ["md", "html", "docx", "pptx", "xlsx", "csv"] {
                        if ui.button(format!("💾 Save .{fmt}")).clicked() {
                            if let Some(t) = crate::tasks::load_tasks().iter().find(|t| t.id == task_forid).cloned() {
                                match crate::tasks::export_task(&t, fmt) {
                                    Ok(path) => {
                                        share_note = Some(format!("Saved {path}", path = path.display()));
                                    }
                                    Err(e) => {
                                        share_note = Some(format!("Export failed: {e}"));
                                    }
                                }
                            }
                        }
                    }
                    ui.separator();
                    if ui.button("🖨 Print (opens formatted HTML)").clicked() {
                        if let Some(t) = crate::tasks::load_tasks().iter().find(|t| t.id == task_forid).cloned() {
                            if let Ok(path) = crate::tasks::export_task(&t, "html") {
                                let _ = open_with_os(&path);
                            }
                        }
                    }
                    if ui.button("✉️ Email… (opens your mail app, no OAuth)").clicked() {
                        let subject = crate::oauth::url_encode(&title_clone);
                        let body_text: String = result_clone.chars().take(1800).collect();
                        let body = crate::oauth::url_encode(&body_text);
                        let _ = open_url_os(&format!("mailto:?subject={subject}&body={body}"));
                    }
                    if ui.button("📄 Open .md in default app").clicked() {
                        if let Some(t) = crate::tasks::load_tasks().iter().find(|t| t.id == task_forid).cloned() {
                            if let Ok(path) = crate::tasks::export_task(&t, "md") {
                                let _ = open_with_os(&path);
                            }
                        }
                    }
                    if ui.button("📂 Open tasks folder").clicked() {
                        let _ = open_with_os(&crate::tasks::task_dir());
                    }
                });
                ui.label(RichText::new("copy · save · print · email · open — your OS apps do the sending").small().color(Color32::from_rgb(145, 155, 175)));
                if let Some(note) = &share_note {
                    self.status = note.clone();
                }
            });
            ui.label(RichText::new("Result — formatted preview").strong());
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    render_md(ui, &task.result, self.bot_color());
                });
            });
        });
    }

    fn show_ask(&mut self, ui: &mut egui::Ui) {
        ui.heading(format!(
            "Ask {} — plan first, then run",
            self.bot().map(|b| b.title()).unwrap_or_default()
        ));
        ui.label("The model plans tool calls from this bot's real tools. Nothing runs until you press Run plan.");
        ui.label("Not sure what to ask? Type “What can you do?” — the bot lists the real tools of its sub-bots, then tell it in plain words (e.g. “create a love song about an older couple, salsa style”). Verified tools per connection live in 🔌 Connections / 🧰 Tools.");
        ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for (who, text) in &self.ask_chat {
                ui.label(
                    RichText::new(who)
                        .strong()
                        .small()
                        .color(if who.starts_with("MCPrs") {
                            self.bot_color()
                        } else {
                            Color32::from_rgb(110, 175, 240)
                        }),
                );
                ui.label(text);
                ui.add_space(4.0);
            }
        });
        ui.add(
            egui::TextEdit::multiline(&mut self.ask_input)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .hint_text(
                    "e.g. list my notes about marmalade, or create a cheerful robot song on Suno",
                ),
        );
        let bot_name = self.selected_bot.clone();
        let task = self.ask_input.trim().to_string();
        ui.horizontal(|ui| {
            if ui.button("👀 Preview plan").clicked() && !task.is_empty() && !bot_name.is_empty()
            {
                self.ask_chat.push(("you".into(), task.clone()));
                let t = task.clone();
                let b = bot_name.clone();
                self.spawn("Planning…", move || {
                    JobMsg::AskPreview(
                        crate::ask_bot(&b, &t, false)
                            .unwrap_or_else(|e| format!("Could not plan:\n{e}")),
                    )
                });
            }
            if ui.button(RichText::new("▶ Run plan").strong()).clicked()
                && !task.is_empty()
                && !bot_name.is_empty()
            {
                let t = task.clone();
                let b = bot_name.clone();
                // Execute the exact approved preview when it contains a
                // parseable plan; otherwise plan+run in one go.
                let approved_plan: Option<serde_json::Value> = {
                    let s = &self.ask_preview;
                    match (s.find('{'), s.rfind('}')) {
                        (Some(a), Some(bb)) if bb > a => {
                            serde_json::from_str::<serde_json::Value>(&s[a..=bb])
                                .ok()
                                .filter(|v| {
                                    v.get("calls")
                                        .and_then(|c| c.as_array())
                                        .map(|arr| !arr.is_empty())
                                        .unwrap_or(false)
                                })
                        }
                        _ => None,
                    }
                };
                if let Some(plan) = approved_plan {
                    self.ask_chat.push((
                        "MCPrs (approved plan)".into(),
                        format!("Running the exact previewed plan:\n{plan}"),
                    ));
                    self.spawn("Running approved plan…", move || {
                        JobMsg::AskRun(
                            crate::execute_approved_plan(&b, &plan, &t)
                                .unwrap_or_else(|e| format!("It did not work:\n{e}")),
                        )
                    });
                } else {
                    self.spawn("Running plan…", move || {
                        JobMsg::AskRun(
                            crate::ask_bot(&b, &t, true)
                                .unwrap_or_else(|e| format!("It did not work:\n{e}")),
                        )
                    });
                }
            }
            if ui.button("Clear").clicked() {
                self.ask_chat.clear();
                self.ask_preview.clear();
            }
        });
        if !self.ask_preview.is_empty() {
            ui.separator();
            ui.label("Latest plan preview:");
            ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                ui.label(RichText::new(&self.ask_preview).monospace().small());
            });
        }
    }

    fn show_connections(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Connections");
            let Some(bot) = self.bot().cloned() else { ui.label("No bot selected."); return; };
            // Guardrail: presets land on the OPEN bot. One click used to add
            // silently to whichever bot was selected (e.g. LinkedIn landing
            // on the daily-song bot during casual browsing) — now a preset
            // click only opens a confirmation naming the target bot.
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(RichText::new(format!(
                    "Presets added here go to the open bot: {} ({}). Its Ask/Tools pool gains that connection's tools; its routines only use what each step names.",
                    bot.title(),
                    bot.name
                )).strong());
                ui.horizontal(|ui| {
                    ui.label("Building something standalone?");
                    if ui.button("🤖 Build a new bot step by step").clicked() {
                        self.pending_preset.clear();
                        self.setup_step = 0;
                        self.screen = Screen::Setup;
                    }
                });
            });
            if bot.connections.is_empty() {
                ui.label("No connections yet — click a Popular preset below (one click adds it), or fill the form at the bottom. The built-in cofi connection is a good first test: it needs no account.");
            }
            let color = c32_of_hex(&bot_color_hex(&bot));
            for conn in &bot.connections {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("●").color(color).size(18.0));
                        ui.label(RichText::new(&conn.name).strong().size(16.0));
                        ui.label(format!("{} · auth: {}", conn.kind, if conn.auth.is_empty() { "none" } else { &conn.auth }));
                        if !conn.enabled {
                            ui.label(RichText::new("(disabled)").small().color(Color32::from_rgb(232, 180, 90)));
                        }
                    });
                    if let Some(u) = &conn.url {
                        ui.label(RichText::new(u).small().color(Color32::from_rgb(145, 155, 175)));
                    }
                    if !conn.command.is_empty() {
                        ui.label(RichText::new(conn.command.join(" ")).small().monospace());
                    }
                    if conn.auth == "oauth" {
                        ui.label(RichText::new(format!("token: {} · stored: {}", oauth::token_info(&home(), &bot.name, &conn.name), oauth::storage_status(&home(), &bot.name, &conn.name))).small());
                    }
                    if conn.auth == "token" {
                        ui.label(RichText::new("⚠ Token comes from an env var — the always-on daemon runs under launchd with a minimal environment and won't see it, so unattended runs may fail login. Browser sign-in connections don't have this problem.").small().color(Color32::from_rgb(232, 180, 90)));
                    }
                    if let Some(cache) = &conn.tool_cache {
                        ui.label(RichText::new(format!("cache: {} tool(s) · {}", cache.tools.len(), crate::tool_cache_age_note(&cache.fetched_at))).small().color(if crate::tool_cache_is_stale(&cache.fetched_at) { Color32::from_rgb(232, 180, 90) } else { Color32::from_rgb(145, 155, 175) }));
                    }
                    if let Some(test) = self.conn_tests.get(&conn.name) {
                        ui.label(RichText::new(test).small().color(if test.starts_with("ok") { Color32::from_rgb(120, 220, 150) } else { Color32::from_rgb(232, 120, 120) }));
                    }
                    ui.horizontal(|ui| {
                        let bname = bot.name.clone();
                        let cname = conn.name.clone();
                        if ui.button("Test").clicked() {
                            self.spawn("Testing connection…", move || {
                                let res = match crate::refresh_tool_cache(&bname, &cname) {
                                    Ok(n) => {
                                        let when = crate::find_bot(&bname)
                                            .ok()
                                            .and_then(|b| {
                                                b.connections
                                                    .iter()
                                                    .find(|c| c.name == cname)
                                                    .and_then(|c| c.tool_cache.clone())
                                            })
                                            .map(|t| t.fetched_at)
                                            .unwrap_or_default();
                                        format!("ok — {n} tool(s) · cached {when}")
                                    }
                                    Err(e) => format!("FAILED: {e}"),
                                };
                                JobMsg::TestConn(cname, res)
                            });
                        }
                        if conn.auth == "oauth" {
                            let bname2 = bot.name.clone();
                            let cname2 = conn.name.clone();
                            let url = conn.url.clone().unwrap_or_default();
                            let cid = conn.client_id.clone();
                            let cenv = conn.client_secret_env.clone();
                            if ui.button("Sign in / re-sign-in").clicked() {
                                self.spawn("Waiting for browser sign-in…", move || {
                                    JobMsg::LoginDone(bname2.clone(), cname2.clone(), oauth::login_full(&home(), &bname2, &cname2, &url, if cid.is_empty() { None } else { Some(&cid) }, if cenv.is_empty() { None } else { Some(&cenv) }).unwrap_or_else(|e| format!("Sign-in failed: {e}")))
                                });
                            }
                        }
                        let cname3 = conn.name.clone();
                        let enabled_now = conn.enabled;
                        if ui.button(if enabled_now { "Disable" } else { "Enable" }).clicked() {
                            let mut list = bots();
                            if let Some(b) = list.iter_mut().find(|b| b.name == self.selected_bot) {
                                if let Some(c) = b.connections.iter_mut().find(|c| c.name == cname3) {
                                    c.enabled = !enabled_now;
                                }
                            }
                            let _ = save("bots.json", &list);
                            self.reload_bots();
                        }
                        if ui.button("Edit").clicked() {
                            self.add_name = conn.name.clone();
                            self.add_kind = conn.kind.clone();
                            self.add_url = conn.url.clone().unwrap_or_default();
                            self.add_command = conn.command.join(" ");
                            self.add_auth = if conn.auth.is_empty() {
                                "none".into()
                            } else {
                                conn.auth.clone()
                            };
                            self.add_token_env = conn.token_env.clone().unwrap_or_default();
                            self.add_client_id = conn.client_id.clone();
                            self.add_client_secret_env = conn.client_secret_env.clone();
                            self.add_env_names = conn.env_names.join(", ");
                            self.editing_conn = conn.name.clone();
                            self.conn_delete_confirm.clear();
                            self.status = format!("Editing {} — change the form below, then Save changes.", conn.name);
                        }
                        let cname_del = conn.name.clone();
                        if ui.button(if self.conn_delete_confirm == cname_del { "⚠ Sure — delete?" } else { "✕ Delete" }).clicked() {
                            if self.conn_delete_confirm == cname_del {
                                let mut list = bots();
                                if let Some(b) = list.iter_mut().find(|b| b.name == self.selected_bot) {
                                    b.connections.retain(|c| c.name != cname_del);
                                }
                                let _ = save("bots.json", &list);
                                if self.editing_conn == cname_del {
                                    self.editing_conn.clear();
                                }
                                self.conn_delete_confirm.clear();
                                self.reload_bots();
                                self.status = format!("Connection {cname_del} deleted.");
                            } else {
                                self.conn_delete_confirm = cname_del;
                            }
                        }
                    });
                });
                ui.add_space(4.0);
            }
            ui.separator();
            ui.heading("Popular presets — click to review, then confirm");
            ui.label(RichText::new("Green = official one-click sign-in · Blue = official, advanced setup · Amber = community server. Clicking a preset does NOT add it yet — it shows what it needs and which bot it would join.").small().color(Color32::from_rgb(145, 155, 175)));
            ui.horizontal_wrapped(|ui| {
                for preset in crate::presets::PRESETS {
                    let label = format!("{} {}", preset.icon, preset.name);
                    let resp = ui
                        .button(RichText::new(label).color(c32_of_hex(preset.tier.color_hex())))
                        .on_hover_text(format!("{} — {}", preset.tier.label(), preset.notes));
                    if resp.clicked() {
                        // Review first: remember the choice, confirm below.
                        let pid = preset.id.to_string();
                        if self.pending_preset == pid {
                            self.pending_preset.clear();
                        } else {
                            self.pending_preset = pid;
                        }
                    }
                }
            });
            if !self.pending_preset.is_empty() {
                if let Some(preset) = crate::presets::find(&self.pending_preset.clone()) {
                    let bot_title = bot.title();
                    let bot_name = bot.name.clone();
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.label(RichText::new(format!(
                            "Add {} {} to {} ({})?",
                            preset.icon, preset.name, bot_title, bot_name
                        )).strong().size(15.0));
                        ui.label(format!("Tier: {}", preset.tier.label()));
                        if preset.kind == "http" {
                            ui.label(format!("Endpoint: {}", preset.url));
                        } else {
                            ui.label(format!("Runs: {}", preset.command.join(" ")));
                        }
                        if preset.auth == "oauth" {
                            ui.label("Sign-in: browser sign-in after adding (Sign in button on its card).");
                        } else if !preset.env_names.is_empty() {
                            ui.label(format!(
                                "Needs these env vars set where MCPrs runs: {}",
                                preset.env_names.join(", ")
                            ));
                        } else {
                            ui.label("Sign-in: none needed — press Test after adding.");
                        }
                        ui.label(RichText::new(preset.notes).small().color(Color32::from_rgb(145, 155, 175)));
                        ui.label("This bot's Ask/Tools pool will include this connection's tools. Other bots are untouched.");
                        ui.horizontal(|ui| {
                            let pid = preset.id.to_string();
                            if ui.button(RichText::new(format!("Yes — add to {bot_title}")).strong()).clicked() {
                                match crate::presets::add_preset(&bot_name.clone(), &pid) {
                                    Ok(_msg) => {
                                        self.load_preset_into_site_form(&pid);
                                        self.pending_preset.clear();
                                        self.preset_report.clear();
                                        self.reload_bots();
                                        self.spawn_preset_verify(bot_name.clone(), pid.clone(), false);
                                    }
                                    Err(e) => self.error = e,
                                }
                            }
                            if ui.button("🤖 Build a new bot instead").clicked() {
                                self.pending_preset.clear();
                                self.setup_step = 0;
                                self.screen = Screen::Setup;
                            }
                            if ui.button("Cancel").clicked() {
                                self.pending_preset.clear();
                            }
                        });
                    });
                }
            }
            if !self.preset_report.is_empty() {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    show_report_text(ui, &self.preset_report.clone());
                });
            }
            ui.add_space(4.0);
            ui.heading("Add a connection");
            egui::Grid::new("add_conn").num_columns(2).show(ui, |ui| {
                ui.label("Name:"); ui.add(egui::TextEdit::singleline(&mut self.add_name)); ui.end_row();
                ui.label("Kind:");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.add_kind, "http".to_string(), "HTTP (MCP url)");
                    ui.radio_value(&mut self.add_kind, "stdio".to_string(), "Local command (stdio)");
                    ui.radio_value(&mut self.add_kind, "cofi".to_string(), "Built-in cofi");
                });
                ui.end_row();
                if self.add_kind == "http" {
                    ui.label("MCP url:"); ui.add(egui::TextEdit::singleline(&mut self.add_url).desired_width(340.0)); ui.end_row();
                    ui.label("Login:");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut self.add_auth, "oauth".to_string(), "browser sign-in");
                        ui.radio_value(&mut self.add_auth, "token".to_string(), "token env var");
                        ui.radio_value(&mut self.add_auth, "none".to_string(), "none");
                    });
                    ui.end_row();
                    if self.add_auth == "token" {
                        ui.label("Token env var:"); ui.add(egui::TextEdit::singleline(&mut self.add_token_env)); ui.end_row();
                    }
                    ui.label("Client id (optional):"); ui.add(egui::TextEdit::singleline(&mut self.add_client_id)); ui.end_row();
                    ui.label("Client secret env:"); ui.add(egui::TextEdit::singleline(&mut self.add_client_secret_env).hint_text("e.g. GOOGLE_CLIENT_SECRET")); ui.end_row();
                }
                if self.add_kind == "stdio" {
                    ui.label("Command:"); ui.add(egui::TextEdit::singleline(&mut self.add_command).desired_width(340.0).hint_text("npx -y some-mcp-server")); ui.end_row();
                }
                ui.label("Env var names (stdio):"); ui.add(egui::TextEdit::singleline(&mut self.add_env_names).desired_width(340.0).hint_text("LINKEDIN_CLIENT_ID, LINKEDIN_CLIENT_SECRET")); ui.end_row();
            });
            let editing = !self.editing_conn.is_empty();
            if ui.button(if editing { "💾 Save changes" } else { "＋ Add connection" }).clicked() {
                self.add_connection();
            }
            if editing && ui.button("Cancel edit").clicked() {
                self.editing_conn.clear();
                self.add_name.clear();
                self.add_url.clear();
                self.add_command.clear();
                self.add_env_names.clear();
                self.status = "Edit cancelled.".into();
            }
            ui.label(RichText::new("For an unknown service use ➕ Add a site (MCP url + docs url) — it probes and verifies for you.").small().color(Color32::from_rgb(145, 155, 175)));
        });
    }

    fn add_connection(&mut self) {
        let name = self.add_name.trim().to_string();
        if name.is_empty() {
            self.error = "connection needs a name".into();
            return;
        }
        if self.selected_bot.is_empty() {
            self.error = "create/select a bot first (🏠 Bot package)".into();
            return;
        }
        let mut list = bots();
        let Some(b) = list.iter_mut().find(|b| b.name == self.selected_bot) else {
            self.error = "bot not found".into();
            return;
        };
        let editing = self.editing_conn.clone();
        let env_names: Vec<String> = self
            .add_env_names
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        b.connections
            .retain(|c| c.name != name && (editing.is_empty() || c.name != editing));
        let conn = match self.add_kind.as_str() {
            "cofi" => Conn {
                name: name.clone(),
                kind: "cofi".into(),
                auth: "none".into(),
                ..Default::default()
            },
            "stdio" => {
                let command: Vec<String> = self
                    .add_command
                    .split_whitespace()
                    .map(|s| s.to_string())
                    .collect();
                if command.is_empty() {
                    self.error = "stdio needs a command".into();
                    return;
                }
                Conn {
                    name: name.clone(),
                    kind: "stdio".into(),
                    command,
                    env_names,
                    ..Default::default()
                }
            }
            _ => {
                if self.add_url.trim().is_empty() {
                    self.error = "http needs an MCP url".into();
                    return;
                }
                Conn {
                    name: name.clone(),
                    kind: "http".into(),
                    url: Some(self.add_url.trim().to_string()),
                    token_env: if self.add_token_env.trim().is_empty() {
                        None
                    } else {
                        Some(self.add_token_env.trim().to_string())
                    },
                    auth: self.add_auth.clone(),
                    client_id: self.add_client_id.trim().to_string(),
                    client_secret_env: self.add_client_secret_env.trim().to_string(),
                    ..Default::default()
                }
            }
        };
        b.connections.push(conn);
        match save("bots.json", &list) {
            Ok(()) => {
                let was_editing = !self.editing_conn.is_empty();
                self.editing_conn.clear();
                self.add_env_names.clear();
                self.status = format!(
                    "Connection {name} {} to {} — press Test.",
                    if was_editing { "saved" } else { "added" },
                    self.bot().map(|x| x.title()).unwrap_or_default()
                );
                self.reload_bots();
            }
            Err(e) => self.error = e,
        }
    }

    fn show_tools(&mut self, ui: &mut egui::Ui) {
        ui.heading("Tools — every tool on every connection, with forms");
        if self.tools_list.is_empty() {
            ui.label("Pick a connection, press Fetch tools (or Test in Connections to cache schemas) — then pick a tool to open its form.");
        }
        let Some(bot) = self.bot().cloned() else {
            ui.label("No bot.");
            return;
        };
        ui.horizontal(|ui| {
            let mut new_conn = self.tools_conn.clone();
            egui::ComboBox::from_id_salt("tools_conn")
                .selected_text(if self.tools_conn.is_empty() {
                    "pick a connection".to_string()
                } else {
                    self.tools_conn.clone()
                })
                .show_ui(ui, |ui| {
                    for c in &bot.connections {
                        ui.selectable_value(&mut new_conn, c.name.clone(), &c.name);
                    }
                });
            let conn_changed = new_conn != self.tools_conn;
            self.tools_conn = new_conn;
            if conn_changed {
                let mut loaded_cache = false;
                if let Some(c) = bot.connections.iter().find(|c| c.name == self.tools_conn) {
                    if let Some(cache) = &c.tool_cache {
                        self.tools_list = cache.tools.clone();
                        loaded_cache = true;
                    }
                }
                if !loaded_cache {
                    // No cache for this connection: never show the previous
                    // connection's tools under the new name.
                    self.tools_list.clear();
                }
                self.tool_idx = None;
                self.form_values.clear();
            }
            let bname = bot.name.clone();
            let cname = self.tools_conn.clone();
            if ui.button("Fetch tools").clicked() && !cname.is_empty() {
                self.spawn("Fetching tools…", move || {
                    let res = match crate::find_bot(&bname) {
                        Ok(b) => match b.connections.iter().find(|c| c.name == cname) {
                            Some(c) => {
                                let cname2 = c.name.clone();
                                crate::refresh_tool_cache(&bname, &cname2).map(|_| {
                                    crate::find_bot(&bname)
                                        .ok()
                                        .and_then(|bb| {
                                            bb.connections
                                                .iter()
                                                .find(|x| x.name == cname2)
                                                .and_then(|x| x.tool_cache.clone())
                                        })
                                        .map(|t| t.tools)
                                        .unwrap_or_default()
                                })
                            }
                            None => Err("connection vanished".into()),
                        },
                        Err(e) => Err(e),
                    };
                    JobMsg::ToolsList(cname, res)
                });
            }
            if let Some(c) = bot.connections.iter().find(|c| c.name == self.tools_conn) {
                if let Some(cache) = &c.tool_cache {
                    ui.label(
                        RichText::new(format!(
                            "cached {} · {} tools (Fetch refreshes)",
                            cache.fetched_at,
                            cache.tools.len()
                        ))
                        .small()
                        .color(Color32::from_rgb(145, 155, 175)),
                    );
                }
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.tools_search)
                    .hint_text("search tools…")
                    .desired_width(200.0),
            );
        });
        let mut clicked_idx: Option<usize> = None;
        ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            for (i, t) in self.tools_list.iter().enumerate() {
                let name = t.get("name").and_then(|n| n.as_str()).unwrap_or("?");
                if !self.tools_search.is_empty()
                    && !name
                        .to_lowercase()
                        .contains(&self.tools_search.to_lowercase())
                {
                    continue;
                }
                if ui
                    .selectable_label(self.tool_idx == Some(i), name)
                    .clicked()
                {
                    clicked_idx = Some(i);
                }
            }
        });
        if let Some(i) = clicked_idx {
            self.tool_idx = Some(i);
            self.form_values.clear();
        }
        if let Some(i) = self.tool_idx {
            if let Some(tool) = self.tools_list.get(i).cloned() {
                ui.separator();
                let tname = tool
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("?")
                    .to_string();
                ui.label(RichText::new(format!("{}.{}", self.tools_conn, tname)).strong());
                if let Some(desc) = tool.get("description").and_then(|d| d.as_str()) {
                    ui.label(
                        RichText::new(desc)
                            .small()
                            .color(Color32::from_rgb(145, 155, 175)),
                    );
                }
                let props = crate::tools::schema_props(&tool);
                // enum values straight from the schema
                let schema_props = tool
                    .get("inputSchema")
                    .and_then(|s| s.get("properties"))
                    .cloned()
                    .unwrap_or(serde_json::json!({}));
                for prop in &props {
                    ui.horizontal(|ui| {
                        ui.label(format!(
                            "{}{}",
                            prop.name,
                            if prop.required { " *" } else { "" }
                        ));
                        ui.label(
                            RichText::new(format!("({})", prop.kind))
                                .small()
                                .color(Color32::from_rgb(145, 155, 175)),
                        );
                        let key = prop.name.clone();
                        let entry = self.form_values.entry(key.clone()).or_default();
                        if prop.kind == "enum" {
                            let options: Vec<String> = schema_props
                                .get(&prop.name)
                                .and_then(|p| p.get("enum"))
                                .and_then(|e| e.as_array())
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                        .collect()
                                })
                                .unwrap_or_default();
                            let mut cur = entry.clone();
                            egui::ComboBox::from_id_salt(format!("enum_{}", prop.name))
                                .selected_text(if cur.is_empty() {
                                    "pick…".to_string()
                                } else {
                                    cur.clone()
                                })
                                .show_ui(ui, |ui| {
                                    for o in &options {
                                        ui.selectable_value(&mut cur, o.clone(), o);
                                    }
                                });
                            *entry = cur;
                        } else if prop.kind == "boolean" {
                            let mut cur = matches!(entry.as_str(), "true" | "yes" | "1");
                            if ui.checkbox(&mut cur, "").changed() {
                                *entry = if cur { "true".into() } else { "false".into() };
                            }
                        } else {
                            ui.add(
                                egui::TextEdit::singleline(entry)
                                    .desired_width(300.0)
                                    .hint_text(&prop.desc),
                            );
                        }
                    });
                }
                // preview
                let args = self.generic_args(&props);
                ui.label("Preview:");
                ui.label(
                    RichText::new(serde_json::to_string_pretty(&args).unwrap_or_default())
                        .monospace()
                        .small(),
                );
                let bname = bot.name.clone();
                let cname = self.tools_conn.clone();
                let tname2 = tname.clone();
                if ui
                    .button(RichText::new("▶ Run this tool").strong())
                    .clicked()
                {
                    let mut verr: Option<String> = None;
                    for prop in &props {
                        let raw = self
                            .form_values
                            .get(&prop.name)
                            .cloned()
                            .unwrap_or_default();
                        let raw = raw.trim();
                        if prop.required && raw.is_empty() {
                            verr = Some(format!("{} is required", prop.name));
                            break;
                        }
                        if raw.is_empty() {
                            continue;
                        }
                        match prop.kind.as_str() {
                            "integer" if raw.parse::<i64>().is_err() => {
                                verr = Some(format!(
                                    "{} must be a whole number (got '{raw}')",
                                    prop.name
                                ));
                                break;
                            }
                            "number" if raw.parse::<f64>().is_err() => {
                                verr =
                                    Some(format!("{} must be a number (got '{raw}')", prop.name));
                                break;
                            }
                            "object" => match serde_json::from_str::<serde_json::Value>(raw) {
                                Ok(v) if v.is_object() => {}
                                _ => {
                                    verr = Some(format!(
                                        "{} must be a JSON object (e.g. a JSON map)",
                                        prop.name
                                    ));
                                    break;
                                }
                            },
                            _ => {}
                        }
                    }
                    if let Some(e) = verr {
                        self.error = e;
                    } else {
                        let args2 = args.clone();
                        self.spawn("Calling tool…", move || {
                            let res = match crate::find_bot(&bname) {
                                Ok(b) => {
                                    let mut held: HashMap<String, crate::mcp::StdioConn> =
                                        HashMap::new();
                                    crate::call_tool(
                                        &b,
                                        &cname,
                                        &tname2,
                                        &args2,
                                        held.get_mut(&cname),
                                    )
                                }
                                Err(e) => Err(e),
                            };
                            JobMsg::CallResult(match res {
                                Ok(r) => format!("{cname}.{tname2} answered:\n{r}"),
                                Err(e) => format!("{cname}.{tname2} failed:\n{e}"),
                            })
                        });
                    }
                }
            }
        }
        if !self.form_output.is_empty() {
            ui.separator();
            ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                ui.label(RichText::new(&self.form_output).monospace().small());
            });
        }
    }

    fn generic_args(&self, props: &[crate::tools::GenProp]) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        for prop in props {
            let raw = self
                .form_values
                .get(&prop.name)
                .cloned()
                .unwrap_or_default();
            if raw.trim().is_empty() && !prop.required {
                continue;
            }
            if prop.kind == "enum" {
                // keep the literal selection; try number coercion
                obj.insert(
                    prop.name.clone(),
                    crate::tools::parse_typed_value(&raw, "string"),
                );
            } else {
                obj.insert(
                    prop.name.clone(),
                    crate::tools::parse_typed_value(&raw, &prop.kind),
                );
            }
        }
        serde_json::Value::Object(obj)
    }

    fn show_songs(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("🎵 Songs (Suno)");
            let has_suno = self.bot().map(|b| b.connections.iter().any(|c| c.name == "suno")).unwrap_or(false);
            if !has_suno {
                ui.label("This bot has no Suno connection yet. Add it in Connections (add-suno) or ➕ Add a site, then sign in.");
                return;
            }
            ui.label("Simple — Suno writes words + style:");
            ui.add(egui::TextEdit::singleline(&mut self.song_desc).desired_width(420.0).hint_text("a cheerful acoustic song about a small robot learning to sing"));
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.song_publish, "publish when done");
                ui.checkbox(&mut self.song_instrumental, "instrumental");
                if ui.button(RichText::new("🎵 Create song").strong()).clicked() {
                    self.create_song(false);
                }
            });
            ui.separator();
            ui.label("Custom — your title, style, full lyrics:");
            egui::Grid::new("song_custom").num_columns(2).show(ui, |ui| {
                ui.label("Title:"); ui.add(egui::TextEdit::singleline(&mut self.song_title).desired_width(300.0)); ui.end_row();
                ui.label("Style:"); ui.add(egui::TextEdit::singleline(&mut self.song_style).desired_width(300.0).hint_text("acoustic folk, warm female vocal")); ui.end_row();
            });
            ui.add(egui::TextEdit::multiline(&mut self.song_lyrics).desired_rows(6).desired_width(f32::INFINITY).hint_text("Your full lyrics…"));
            if ui.button("🎵 Create custom song").clicked() {
                self.create_song(true);
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("My songs:");
                if ui.button("↻ Refresh library").clicked() {
                    let bname = self.selected_bot.clone();
                    self.spawn("Loading songs…", move || {
                        let res = match crate::find_bot(&bname) {
                            Ok(b) => {
                                let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
                                crate::call_tool(&b, "suno", "library-list", &serde_json::json!({"limit": 30}), held.get_mut("suno"))
                                    .map(|text| crate::tools::parse_library(&text))
                            }
                            Err(e) => Err(e),
                        };
                        JobMsg::SongLibrary(res)
                    });
                }
            });
            let selected_for_songs = self.selected_bot.clone();
            let songs_snapshot = self.songs.clone();
            for (i, s) in songs_snapshot.iter().enumerate() {
                let dot = if s.status.contains("complete") {
                    Color32::from_rgb(120, 220, 150)
                } else if s.status.is_empty() {
                    Color32::from_rgb(145, 155, 175)
                } else {
                    Color32::from_rgb(232, 180, 90)
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(dot));
                    ui.label(RichText::new(&s.title).strong());
                    ui.label(format!("[{}] {}", s.status, s.id));
                    let id = s.id.clone();
                    let bname = selected_for_songs.clone();
                    let audio_url = s.audio_url.clone();
                    if ui.small_button("▶ Play").clicked() {
                        if !audio_url.is_empty() {
                            match open_url_os(&audio_url) {
                                Ok(()) => self.status = "Opening song…".into(),
                                Err(e) => self.error = e,
                            }
                        } else {
                            let bplay = bname.clone();
                            let idp = id.clone();
                            self.spawn("Finding song link…", move || {
                                let url = match crate::find_bot(&bplay) {
                                    Ok(b) => {
                                        let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
                                        match crate::call_tool(&b, "suno", "audio-retrieve", &serde_json::json!({"id": idp}), held.get_mut("suno")) {
                                            Ok(text) => crate::tools::audio_url_from(&text),
                                            Err(_) => String::new(),
                                        }
                                    }
                                    Err(_) => String::new(),
                                };
                                JobMsg::SongPlay(url)
                            });
                        }
                    }
                    if ui.small_button("Show").clicked() {
                        let b2 = bname.clone();
                        self.spawn("Loading song…", move || {
                            let r = match crate::find_bot(&b2) {
                                Ok(b) => {
                                    let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
                                    crate::call_tool(&b, "suno", "audio-retrieve", &serde_json::json!({"id": id}), held.get_mut("suno"))
                                }
                                Err(e) => Err(e),
                            };
                            JobMsg::SongAction(match r { Ok(x) => x, Err(e) => format!("failed: {e}") })
                        });
                    }
                    let id2 = s.id.clone();
                    let bname2 = bname.clone();
                    if ui.small_button("Publish").clicked() {
                        self.spawn("Publishing…", move || {
                            let r = match crate::find_bot(&bname2) {
                                Ok(b) => {
                                    let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
                                    crate::call_tool(&b, "suno", "audio-settings", &serde_json::json!({"id": id2, "visibility": "public"}), held.get_mut("suno"))
                                }
                                Err(e) => Err(e),
                            };
                            JobMsg::SongAction(match r { Ok(x) => format!("published: {x}"), Err(e) => format!("publish failed: {e}") })
                        });
                    }
                    let id3 = s.id.clone();
                    let bname3 = bname.clone();
                    if ui.small_button("Private").clicked() {
                        self.spawn("Making private…", move || {
                            let r = match crate::find_bot(&bname3) {
                                Ok(b) => {
                                    let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
                                    crate::call_tool(&b, "suno", "audio-settings", &serde_json::json!({"id": id3, "visibility": "private"}), held.get_mut("suno"))
                                }
                                Err(e) => Err(e),
                            };
                            JobMsg::SongAction(match r { Ok(x) => format!("made private: {x}"), Err(e) => format!("failed: {e}") })
                        });
                    }
                    let _ = i;
                });
            }
            if !self.song_output.is_empty() {
                ui.separator();
                ui.label("Output:");
                ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    ui.label(RichText::new(&self.song_output).monospace().small());
                });
            }
        });
    }

    fn create_song(&mut self, custom: bool) {
        let (desc, lyrics, style, title) = if custom {
            (
                String::new(),
                self.song_lyrics.clone(),
                self.song_style.clone(),
                self.song_title.clone(),
            )
        } else {
            // Simple mode: fold style/language into the description (a
            // separate style param mixed with description is a Suno 400).
            (
                crate::simple_mode_description(&self.song_desc, &self.song_style),
                String::new(),
                String::new(),
                String::new(),
            )
        };
        let publish = self.song_publish;
        let instrumental = self.song_instrumental;
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let key = format!("mcprs-{secs}-{}", std::process::id());
        let args =
            match crate::build_create_args(&desc, &lyrics, &style, &title, instrumental, &key) {
                Ok(a) => a,
                Err(e) => {
                    self.error = e;
                    return;
                }
            };
        let bname = self.selected_bot.clone();
        self.pull_cancel.store(false, Ordering::SeqCst);
        let cancel = self.pull_cancel.clone();
        self.spawn_streaming(
            "Creating song on Suno (can take a minute)…",
            move |progress| {
                let call = |tool: &str, a: serde_json::Value| -> Result<String, String> {
                    let bot = crate::find_bot(&bname)?;
                    let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
                    crate::call_tool(&bot, "suno", tool, &a, held.get_mut("suno"))
                };
                let _ = progress.send(JobMsg::Progress("Asking Suno to create your song…".into()));
                let out = match call("audio-create", args) {
                    Ok(made) => {
                        let ids = crate::clip_ids(&made);
                        let _ = progress.send(JobMsg::Progress(
                            "Suno accepted — waiting for it to finish…".into(),
                        ));
                        let mut out = format!("Suno started your song.\n{made}");
                        if cancel.load(Ordering::SeqCst) {
                            let _ = progress.send(JobMsg::SongCreate(format!(
                                "{out}\n\nCancelled before waiting — Suno may still finish it; press Refresh library to check."
                            )));
                            return;
                        }
                        if !ids.is_empty() {
                            if let Ok(done) = call(
                                "audio-wait",
                                serde_json::json!({"ids": ids, "until": "complete"}),
                            ) {
                                out.push_str(&format!("\n\nFinished:\n{done}"));
                            }
                            if publish {
                                if cancel.load(Ordering::SeqCst) {
                                    out.push_str("\n\nPublish cancelled — the song exists but was not published.");
                                    let _ = progress.send(JobMsg::SongCreate(out));
                                    return;
                                }
                                let _ = progress
                                    .send(JobMsg::Progress("Finished — publishing…".into()));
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
                let _ = progress.send(JobMsg::SongCreate(out));
            },
        );
    }

    fn show_routines(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Routines — durable daily work");
            ui.label("Tool steps call connections; LLM steps write with {{bot.daily_focus}} / {{bot.topic}} in mind. Outputs chain: {{steps.draft.output}}.");
            let bot_color = self.bot_color();
            let mut select: Option<String> = None;
            let bot_hex_fallback = format!("#{:02X}{:02X}{:02X}", bot_color.r(), bot_color.g(), bot_color.b());
            for r in &self.routines {
                let rc = c32_of_hex(if r.color.is_empty() { &bot_hex_fallback } else { &r.color });
                let approved = crate::routine_approved(r);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(rc).size(16.0));
                    if ui.selectable_label(self.selected_routine == r.name, RichText::new(&r.name).strong()).clicked() {
                        select = Some(r.name.clone());
                    }
                    ui.label(engine::describe_schedule(r));
                    ui.label(RichText::new(if approved { "✓ approved" } else { "⚠ needs review" }).small().color(if approved { Color32::from_rgb(120, 220, 150) } else { Color32::from_rgb(232, 180, 90) }));
                    if !r.enabled {
                        ui.label(RichText::new("disabled").small());
                    }
                });
            }
            if let Some(s) = select {
                self.selected_routine = s;
                self.sync_schedule_editors();
            }
            ui.horizontal(|ui| {
                ui.label("New routine:");
                ui.add(egui::TextEdit::singleline(&mut self.new_routine_name).hint_text("name, e.g. daily-linkedin-post").desired_width(240.0));
                if ui.button("＋ Create routine").clicked() {
                    let name = self.new_routine_name.trim().to_string();
                    if name.is_empty() || self.selected_bot.is_empty() {
                        self.error = "routine needs a name and a selected bot".into();
                    } else if self.routines.iter().any(|r| r.name == name) {
                        self.error = format!("routine {name} already exists for this bot");
                    } else {
                        let mut all: Vec<Routine> = load("routines.json");
                        all.push(Routine {
                            name: name.clone(),
                            bot: self.selected_bot.clone(),
                            every_mins: Some(1440),
                            approval_state: "needs_review".to_string(),
                            ..Default::default()
                        });
                        match save("routines.json", &all) {
                            Ok(()) => {
                                self.selected_routine = name.clone();
                                self.new_routine_name.clear();
                                self.reload_routines();
                                self.sync_schedule_editors();
                                self.status = format!("Routine {name} created (needs review). Add steps below, dry-run, then Approve.");
                            }
                            Err(e) => self.error = e,
                        }
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Templates:");
                if ui.button("📝 Daily post (draft → tool)").clicked() {
                    self.create_template_routine("daily-post-draft", Routine {
                        name: "daily-post-draft".into(),
                        bot: self.selected_bot.clone(),
                        steps: vec![
                            Step {
                                id: "draft".into(),
                                kind: "llm".into(),
                                prompt: "Write a short, human LinkedIn post about {{bot.topic}}. Today's focus for this bot: {{bot.daily_focus}}. No hashtags spam, no emojis overload. Plain text only.".into(),
                                output_as: "post_text".into(),
                                ..Default::default()
                            },
                            Step::tool_step("linkedin", "linkedin_post_create", serde_json::json!({"text": "{{steps.draft.output}}"})),
                        ],
                        schedule: Some(crate::Schedule { kind: "daily".into(), at: "09:00".into(), misfire: "run_once".into(), ..Default::default() }),
                        inputs: serde_json::json!({"topics": []}),
                        approval_state: "needs_review".to_string(),
                        ..Default::default()
                    });
                }
                if ui.button("🎵 Daily song").clicked() {
                    self.create_template_routine("daily-song", Routine {
                        name: "daily-song".into(),
                        bot: self.selected_bot.clone(),
                        steps: vec![Step::tool_step("suno", "audio-create", serde_json::json!({"description": "{{bot.daily_focus}}", "idempotency_key": "daily-song"}))],
                        schedule: Some(crate::Schedule { kind: "daily".into(), at: "09:00".into(), misfire: "run_once".into(), ..Default::default() }),
                        every_mins: Some(1440),
                        approval_state: "needs_review".to_string(),
                        ..Default::default()
                    });
                }
            });
            ui.separator();
            self.show_routine_editor(ui);
            if !self.routine_output.is_empty() {
                ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    ui.label(RichText::new(&self.routine_output).monospace().small());
                });
            }
        });
    }

    fn show_routine_editor(&mut self, ui: &mut egui::Ui) {
        let Some(r) = self
            .routines
            .iter()
            .find(|x| x.name == self.selected_routine)
            .cloned()
        else {
            if self.routines.is_empty() {
                ui.label("No routines yet — create one above (or start from a template), then add steps here.");
            } else {
                ui.label("Pick a routine above.");
            }
            return;
        };
        ui.heading(format!("Routine: {}", r.name));
        ui.label(format!(
            "bot: {} · {} step(s) · approval: {} · retries: {}",
            r.bot,
            r.steps.len(),
            r.approval_state,
            r.retries
        ));
        if !crate::routine_approved(&r) {
            ui.label(
                RichText::new("⚠ Needs review — the daemon will skip this routine until you press ✓ Approve current definition below.")
                    .color(Color32::from_rgb(232, 180, 90)),
            );
        }
        // schedule editor
        ui.label("Schedule:");
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("sched_kind")
                .selected_text(self.sched_kind.clone())
                .show_ui(ui, |ui| {
                    for k in ["interval", "daily", "weekly", "cron"] {
                        ui.selectable_value(&mut self.sched_kind, k.to_string(), k);
                    }
                });
            match self.sched_kind.as_str() {
                "daily" => {
                    ui.add(egui::TextEdit::singleline(&mut self.sched_at).desired_width(70.0));
                    ui.label("HH:MM local");
                }
                "weekly" => {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.sched_weekdays).desired_width(110.0),
                    );
                    ui.label("weekdays 0=Mon…6=Sun");
                    ui.add(egui::TextEdit::singleline(&mut self.sched_at).desired_width(70.0));
                }
                "cron" => {
                    ui.add(egui::TextEdit::singleline(&mut self.sched_cron).desired_width(220.0));
                }
                _ => {
                    ui.add(egui::TextEdit::singleline(&mut self.sched_every).desired_width(80.0));
                    ui.label("minutes between runs");
                }
            }
            if ui.button("Save schedule").clicked() {
                self.save_schedule();
            }
        });
        ui.horizontal(|ui| {
            if ui.button(if r.enabled { "Disable routine" } else { "Enable routine" }).clicked() {
                if let Some(rr) = self.selected_routine_mut() {
                    rr.enabled = !rr.enabled;
                }
                self.save_routines_all();
                self.status = "Routine enabled state saved.".into();
            }
            if ui.button("✓ Approve current definition").clicked() {
                if let Some(rr) = self.selected_routine_mut() {
                    engine::approve(rr);
                }
                self.save_routines_all();
                self.status = "Approved — the daemon may now run this unattended. Any later edit flips it back to needs-review.".into();
            }
            if ui.button("⧉ Duplicate routine").clicked() {
                let mut copy = r.clone();
                let base = format!("{}-copy", r.name);
                let mut candidate = base.clone();
                let mut n = 2;
                while self.routines.iter().any(|x| x.name == candidate) {
                    candidate = format!("{base}-{n}");
                    n += 1;
                }
                copy.name = candidate.clone();
                copy.approval_state = "needs_review".to_string();
                copy.approval_hash = String::new();
                self.routines.push(copy);
                self.save_routines_all();
                self.selected_routine = candidate.clone();
                self.sync_schedule_editors();
                self.status = format!("Duplicated as {candidate} (needs review before the daemon runs it).");
            }
            let rname = r.name.clone();
            let bname = r.bot.clone();
            if ui.button("🔍 Dry-run (render only)").clicked() {
                let rr = r.clone();
                self.spawn("Dry-running…", move || {
                    let text = match crate::find_bot(&bname) {
                        Ok(bot) => {
                            let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
                            let mut pool: HashMap<String, crate::mcp::HttpConn> = HashMap::new();
                            let mut runtime = engine::Runtime::new(&mut held, &mut pool);
                            let mut llm = |p: &str, m: &str| crate::llm_ask(p, m);
                            let rec = engine::execute(&bot, &rr, &mut runtime, engine::RunMode::DryRun, 1, &mut llm);
                            let _ = engine::append_run(&home(), &rec);
                            rec.steps.iter().map(|s| format!("{} {} -> {}", s.id, s.label, s.output)).collect::<Vec<_>>().join("\n")
                        }
                        Err(e) => e,
                    };
                    JobMsg::RoutineRun(rname, text)
                });
            }
            let rname2 = r.name.clone();
            let bname2 = r.bot.clone();
            if ui.button(RichText::new("▶ Run now").strong()).clicked() {
                let rr = r.clone();
                self.spawn("Running routine…", move || {
                    let text = match crate::find_bot(&bname2) {
                        Ok(bot) => {
                            let mut held: HashMap<String, crate::mcp::StdioConn> = HashMap::new();
                            let mut pool: HashMap<String, crate::mcp::HttpConn> = HashMap::new();
                            let mut runtime = engine::Runtime::new(&mut held, &mut pool);
                            let mut llm = |p: &str, m: &str| crate::llm_ask(p, m);
                            let rec = engine::execute(&bot, &rr, &mut runtime, engine::RunMode::Live, 1, &mut llm);
                            let _ = engine::append_run(&home(), &rec);
                            if rec.status == "failed" {
                                format!("FAILED: {}\n{}", rec.error, rec.steps.iter().map(|s| format!("{} {} -> {}", s.id, s.label, if s.ok { s.output.clone() } else { s.error.clone() })).collect::<Vec<_>>().join("\n"))
                            } else {
                                rec.steps.iter().map(|s| format!("{} {} -> {}", s.id, s.label, s.output)).collect::<Vec<_>>().join("\n")
                            }
                        }
                        Err(e) => e,
                    };
                    JobMsg::RoutineRun(rname2, text)
                });
            }
        });
        ui.label("Steps:");
        let mut delete_idx: Option<usize> = None;
        for (i, s) in r.steps.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "{}. {}",
                    i + 1,
                    if s.effective_kind() == "llm" {
                        format!(
                            "🤖 llm {} → {}: {}",
                            s.id,
                            s.output_as,
                            s.prompt.chars().take(80).collect::<String>()
                        )
                    } else {
                        format!(
                            "🧰 {}.{} args={}",
                            s.connection,
                            s.tool,
                            s.arguments.to_string().chars().take(80).collect::<String>()
                        )
                    }
                ));
                if ui.small_button("✕").clicked() {
                    delete_idx = Some(i);
                }
            });
        }
        if let Some(i) = delete_idx {
            if let Some(rr) = self.selected_routine_mut() {
                if i < rr.steps.len() {
                    rr.steps.remove(i);
                }
                engine::mark_edited(rr);
            }
            self.save_routines_all();
        }
        ui.separator();
        ui.label(RichText::new("Add tool step").strong());
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.step_conn)
                    .hint_text("connection")
                    .desired_width(120.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.step_tool)
                    .hint_text("tool")
                    .desired_width(160.0),
            );
        });
        ui.add(egui::TextEdit::multiline(&mut self.step_args).desired_rows(2).desired_width(f32::INFINITY).hint_text("arguments JSON — templates allowed, e.g. {\"text\": \"{{steps.draft.output}}\"}"));
        if ui.button("＋ Add tool step").clicked() {
            let parsed: Result<serde_json::Value, String> = serde_json::from_str(&self.step_args)
                .map_err(|e| e.to_string())
                .and_then(|v: serde_json::Value| {
                    if v.is_object() {
                        Ok(v)
                    } else {
                        Err("arguments must be a JSON object".to_string())
                    }
                });
            match parsed {
                Ok(args) => {
                    let step_conn = self.step_conn.clone();
                    let step_tool = self.step_tool.clone();
                    if let Some(rr) = self.selected_routine_mut() {
                        rr.steps.push(Step::tool_step(&step_conn, &step_tool, args));
                        engine::mark_edited(rr);
                    }
                    self.save_routines_all();
                    self.status = "Step added (needs review before daemon runs it).".into();
                }
                Err(e) => {
                    self.error = format!("Arguments are not valid JSON ({e}) — nothing was added. Example: {{\"text\": \"hi\"}}");
                }
            }
        }
        ui.label(RichText::new("Add LLM step").strong());
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.llm_id)
                    .hint_text("step id")
                    .desired_width(110.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.llm_output)
                    .hint_text("output_as")
                    .desired_width(130.0),
            );
        });
        ui.add(egui::TextEdit::multiline(&mut self.llm_prompt).desired_rows(3).desired_width(f32::INFINITY).hint_text("Prompt template — try: Write a short post about {{bot.topic}} in the voice of today's focus: {{bot.daily_focus}}"));
        if ui.button("＋ Add LLM step").clicked() {
            let id = if self.llm_id.trim().is_empty() {
                "draft".to_string()
            } else {
                self.llm_id.trim().to_string()
            };
            let llm_prompt = self.llm_prompt.clone();
            let llm_out = if self.llm_output.trim().is_empty() {
                id.clone()
            } else {
                self.llm_output.trim().to_string()
            };
            if let Some(rr) = self.selected_routine_mut() {
                rr.steps.push(Step {
                    id: id.clone(),
                    kind: "llm".into(),
                    prompt: llm_prompt,
                    output_as: llm_out,
                    ..Default::default()
                });
                engine::mark_edited(rr);
            }
            self.save_routines_all();
            self.status = "LLM step added (needs review before daemon runs it).".into();
        }
        let _ = routine_hash(&r);
    }

    fn create_template_routine(&mut self, name: &str, routine: Routine) {
        if self.routines.iter().any(|r| r.name == name) {
            self.selected_routine = name.to_string();
            self.sync_schedule_editors();
            self.status = format!("Template {name} already exists for this bot — selected it.");
            return;
        }
        // Step ids for the tool template must chain from the llm step id.
        let mut all: Vec<Routine> = load("routines.json");
        all.push(routine);
        match save("routines.json", &all) {
            Ok(()) => {
                self.selected_routine = name.to_string();
                self.reload_routines();
                self.sync_schedule_editors();
                self.status = format!("Template {name} created (needs review). Edit connection/tool names to match your MCP, dry-run it, then Approve.");
            }
            Err(e) => self.error = e,
        }
    }

    fn save_schedule(&mut self) {
        let mut sch = crate::Schedule {
            kind: self.sched_kind.clone(),
            misfire: "run_once".into(),
            ..Default::default()
        };
        match self.sched_kind.as_str() {
            "daily" => sch.at = self.sched_at.clone(),
            "weekly" => {
                sch.weekdays = self
                    .sched_weekdays
                    .split(',')
                    .filter_map(|d| d.trim().parse().ok())
                    .collect();
                sch.at = self.sched_at.clone();
            }
            "cron" => sch.expr = self.sched_cron.clone(),
            _ => sch.every_mins = self.sched_every.trim().parse().ok(),
        }
        if sch.kind == "cron"
            && engine::next_cron(&sch.expr, engine::now_local()).is_none()
            && !sch.expr.is_empty()
        {
            self.error = format!("cron {:?} never matches in the next 8 days", sch.expr);
            return;
        }
        if let Some(rr) = self.selected_routine_mut() {
            rr.schedule = Some(sch);
            if rr.schedule.as_ref().map(|s| s.kind.as_str()) == Some("interval") {
                rr.every_mins = rr.schedule.as_ref().and_then(|s| s.every_mins);
            }
            engine::mark_edited(rr);
        }
        self.save_routines_all();
        self.status = format!(
            "Schedule saved ({}) — approve to let the daemon run it unattended.",
            self.sched_kind
        );
    }

    fn show_calendar(&mut self, ui: &mut egui::Ui) {
        // Month arithmetic helpers (local, pure).
        fn shift_month(y: i32, m: u32, delta: i32) -> (i32, u32) {
            let total = y * 12 + (m as i32 - 1) + delta;
            (total.div_euclid(12), (total.rem_euclid(12) + 1) as u32)
        }
        fn month_name(m: u32) -> &'static str {
            [
                "January",
                "February",
                "March",
                "April",
                "May",
                "June",
                "July",
                "August",
                "September",
                "October",
                "November",
                "December",
            ]
            .get((m.clamp(1, 12) - 1) as usize)
            .copied()
            .unwrap_or("?")
        }
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("📅 Calendar — routines & runs");
            ui.label("Every routine's upcoming occurrences plus your run history. Export or subscribe from 🏠 Overview / Settings.");
            let (y, m) = (self.cal_year, self.cal_month);
            ui.horizontal(|ui| {
                if ui.button("◀ Prev").clicked() {
                    let (ny, nm) = shift_month(y, m, -1);
                    self.cal_year = ny;
                    self.cal_month = nm;
                }
                ui.label(RichText::new(format!("{} {}", month_name(m), y)).strong().size(18.0));
                if ui.button("Next ▶").clicked() {
                    let (ny, nm) = shift_month(y, m, 1);
                    self.cal_year = ny;
                    self.cal_month = nm;
                }
                if ui.button("Today").clicked() {
                    let today = crate::engine::now_local();
                    self.cal_year = today.year();
                    self.cal_month = today.month();
                    self.cal_selected = today.format("%Y-%m-%d").to_string();
                }
            });
            let Some(bot) = self.bot().cloned() else {
                ui.label("No bot selected.");
                return;
            };
            let accent = self.bot_color();
            let first = match NaiveDate::from_ymd_opt(y, m, 1) {
                Some(d) => d,
                None => return,
            };
            let (ny, nm) = shift_month(y, m, 1);
            let next_first = NaiveDate::from_ymd_opt(ny, nm, 1).unwrap();
            let days_in_month = next_first.pred_opt().unwrap().day();
            let month_start = chrono::Local.from_local_datetime(&first.and_hms_opt(0, 0, 0).unwrap()).single().unwrap();
            let month_end = chrono::Local.from_local_datetime(&next_first.and_hms_opt(0, 0, 0).unwrap()).single().unwrap();
            let today = crate::engine::now_local().date_naive();
            // Occurrences: (routine name, bot/routine color hex, "HH:MM")
            let mut occ_by_day: HashMap<NaiveDate, Vec<(String, String, String)>> = HashMap::new();
            let last_map: HashMap<String, u64> = load("daemon_state.json");
            for r in &self.routines {
                let hex = if r.color.is_empty() {
                    bot_color_hex(&bot)
                } else {
                    r.color.clone()
                };
                let last_dt = last_map
                    .get(&r.name)
                    .and_then(|e| chrono::TimeZone::timestamp_opt(&chrono::Local, *e as i64, 0).single());
                for occ in engine::routine_occurrences(r, last_dt, month_start, month_end) {
                    occ_by_day
                        .entry(occ.date_naive())
                        .or_default()
                        .push((r.name.clone(), hex.clone(), occ.format("%H:%M").to_string()));
                }
            }
            let mut runs_by_day: HashMap<NaiveDate, Vec<(String, String)>> = HashMap::new();
            for rec in self.runs.iter().filter(|r| r.bot == bot.name) {
                if let Ok(d) = chrono::DateTime::parse_from_str(&rec.started_at, "%Y-%m-%dT%H:%M:%S%z") {
                    runs_by_day
                        .entry(d.date_naive())
                        .or_default()
                        .push((rec.routine.clone(), rec.status.clone()));
                }
            }
            let lead = first.weekday().num_days_from_monday() as i64;
            let total_cells = lead + days_in_month as i64;
            let mut select_date: Option<String> = None;
            egui::Grid::new("cal_grid").num_columns(7).spacing([6.0, 6.0]).show(ui, |ui| {
                for h in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] {
                    ui.label(RichText::new(h).strong().small());
                }
                ui.end_row();
                for cell in 0..total_cells {
                    if cell < lead {
                        ui.label("");
                    } else {
                        let day_num = (cell - lead + 1) as u32;
                        let date = NaiveDate::from_ymd_opt(y, m, day_num).unwrap();
                        let is_today = date == today;
                        let resp = ui
                            .group(|ui| {
                                ui.set_min_size(egui::vec2(118.0, 62.0));
                                let mut head = RichText::new(format!("{day_num}"));
                                if is_today {
                                    head = head.strong().color(accent);
                                }
                                ui.label(head);
                                if let Some(occs) = occ_by_day.get(&date) {
                                    for (name, hex, time) in occs.iter().take(3) {
                                        ui.label(RichText::new(format!("● {time} {name}")).small().color(c32_of_hex(hex)));
                                    }
                                    if occs.len() > 3 {
                                        ui.label(RichText::new(format!("+{} more", occs.len() - 3)).small().color(Color32::from_rgb(145, 155, 175)));
                                    }
                                }
                                if let Some(rs) = runs_by_day.get(&date) {
                                    let ok = rs.iter().filter(|r| r.1 == "success").count();
                                    ui.label(RichText::new(format!("▶ {} run(s) · {ok} ok", rs.len())).small());
                                }
                            })
                            .response;
                        if resp.clicked() {
                            select_date = Some(date.format("%Y-%m-%d").to_string());
                        }
                    }
                    if (cell + 1) % 7 == 0 {
                        ui.end_row();
                    }
                }
            });
            if let Some(d) = select_date {
                self.cal_selected = d;
            }
            ui.separator();
            let sel = NaiveDate::parse_from_str(&self.cal_selected, "%Y-%m-%d").unwrap_or(today);
            ui.heading(format!("{}", sel.format("%A %Y-%m-%d")));
            let mut any = false;
            if let Some(occs) = occ_by_day.get(&sel) {
                any = true;
                ui.label(RichText::new("Scheduled:").strong());
                for (name, hex, time) in occs {
                    ui.label(RichText::new(format!("● {time} — {name}")).color(c32_of_hex(hex)));
                }
            }
            if let Some(rs) = runs_by_day.get(&sel) {
                any = true;
                ui.label(RichText::new("Runs:").strong());
                for (name, status) in rs {
                    let col = match status.as_str() {
                        "success" => Color32::from_rgb(120, 220, 150),
                        "failed" => Color32::from_rgb(232, 120, 120),
                        _ => Color32::from_rgb(232, 180, 90),
                    };
                    ui.label(RichText::new(format!("▶ {name} — {status}")).color(col));
                }
            }
            if !any {
                ui.label("Nothing scheduled or run this day. Routines you create in 🔁 Routines land here automatically.");
            }
        });
    }

    fn show_runs(&mut self, ui: &mut egui::Ui) {
        ui.heading("Runs");
        if ui.button("↻ Reload runs").clicked() {
            self.runs = engine::load_runs(&home());
        }
        if self.runs.is_empty() {
            ui.label("No runs recorded yet. Dry-run or run a routine, or wait for the daemon.");
            return;
        }
        let mut expand: Option<String> = None;
        ScrollArea::vertical().show(ui, |ui| {
            for rec in self.runs.iter().rev().take(100) {
                let (dot, label) = match rec.status.as_str() {
                    "success" => (Color32::from_rgb(120, 220, 150), "success"),
                    "failed" => (Color32::from_rgb(232, 120, 120), "failed"),
                    _ => (Color32::from_rgb(232, 180, 90), "dry-run"),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(dot));
                    ui.label(RichText::new(format!("{} ", rec.routine)).strong());
                    ui.label(format!("{} · {} · bot {}", label, rec.started_at, rec.bot));
                    if ui
                        .small_button(if self.expanded_run == rec.run_id {
                            "hide"
                        } else {
                            "steps"
                        })
                        .clicked()
                    {
                        expand = Some(rec.run_id.clone());
                    }
                });
                if self.expanded_run == rec.run_id {
                    for s in &rec.steps {
                        ui.label(
                            RichText::new(format!(
                                "  {} {} {}",
                                s.id,
                                s.label,
                                if s.ok { "✓" } else { "✗" }
                            ))
                            .small(),
                        );
                        let body = if s.ok { &s.output } else { &s.error };
                        ui.label(
                            RichText::new(body.chars().take(600).collect::<String>())
                                .monospace()
                                .small()
                                .color(Color32::from_rgb(170, 178, 195)),
                        );
                    }
                    if !rec.error.is_empty() && rec.status == "failed" {
                        ui.label(
                            RichText::new(&rec.error)
                                .small()
                                .color(Color32::from_rgb(232, 120, 120)),
                        );
                    }
                }
                ui.add_space(2.0);
            }
        });
        if let Some(id) = expand {
            self.expanded_run = if self.expanded_run == id {
                String::new()
            } else {
                id
            };
        }
    }

    fn show_add_site(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Add a new site — MCP url + docs url");
            ui.label("MCPrs probes the MCP url, reads the docs for login clues, and verifies tools. Nothing is trusted until you confirm below.");
            ui.horizontal(|ui| {
                for preset in crate::presets::PRESETS {
                    let label = format!("{} {}", preset.icon, preset.name);
                    if ui
                        .button(RichText::new(label).color(c32_of_hex(preset.tier.color_hex())))
                        .on_hover_text(format!("{} — {}", preset.tier.label(), preset.notes))
                        .clicked()
                    {
                        self.site_name = preset.id.to_string();
                        self.site_transport = preset.kind.to_string();
                        self.site_mcp = if preset.kind == "http" {
                            preset.url.to_string()
                        } else {
                            preset.command.join(" ")
                        };
                        self.site_docs = preset.docs_url.to_string();
                        self.status = format!("Preset {} filled in — Analyze, confirm, Save.", preset.name);
                    }
                }
            });
            egui::Grid::new("add_site_grid").num_columns(2).show(ui, |ui| {
                ui.label("Name:"); ui.add(egui::TextEdit::singleline(&mut self.site_name).desired_width(260.0)); ui.end_row();
                ui.label("Transport:");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.site_transport, "http".to_string(), "HTTP MCP url");
                    ui.radio_value(&mut self.site_transport, "stdio".to_string(), "Local command");
                });
                ui.end_row();
                if self.site_transport == "http" {
                    ui.label("MCP url:"); ui.add(egui::TextEdit::singleline(&mut self.site_mcp).desired_width(380.0)); ui.end_row();
                } else {
                    ui.label("Command:"); ui.add(egui::TextEdit::singleline(&mut self.site_mcp).desired_width(380.0).hint_text("npx -y some-mcp-server")); ui.end_row();
                }
                ui.label("Docs url (optional):"); ui.add(egui::TextEdit::singleline(&mut self.site_docs).desired_width(380.0)); ui.end_row();
            });
            if ui.button("🔎 Check for an MCP server (search web + notes + docs)").clicked() {
                self.spawn_site_research();
            }
            if ui.button("🔍 Analyze site").clicked() {
                self.spawn_site_analyze();
            }
            if !self.site_report.is_empty() {
                ui.separator();
                ui.label(RichText::new("Report — verdict first, evidence collapsed below:").strong());
                show_report_text(ui, &self.site_report.clone());
                if self.site_draft.is_some() {
                    let unreachable = self.site_draft.as_ref().map(|d| !d.reachable).unwrap_or(false);
                    let guessed = self.site_draft.as_ref().map(|d| d.guessed).unwrap_or(false);
                    let btn_label = if unreachable {
                        "💾 Save anyway (endpoint unreachable — unverified)"
                    } else if guessed {
                        "💾 Save connection (login type guessed — confirm in report)"
                    } else {
                        "💾 Save connection for this bot"
                    };
                    if ui.button(RichText::new(btn_label).strong()).clicked() {
                        self.save_site_draft();
                    }
                }
            }
        });
    }

    fn remove_connection(&mut self, bot_name: &str, conn_name: &str) {
        let mut list = bots();
        if let Some(b) = list.iter_mut().find(|b| b.name == bot_name) {
            b.connections.retain(|c| c.name != conn_name);
        }
        match save("bots.json", &list) {
            Ok(()) => {
                if self.editing_conn == conn_name {
                    self.editing_conn.clear();
                }
                if self.wiz_remove_confirm == conn_name {
                    self.wiz_remove_confirm.clear();
                }
                self.preset_report.clear();
                self.reload_bots();
                self.status = format!(
                    "Removed {conn_name} from {bot_name} — its tools left this bot's pool. Re-add anytime from the presets."
                );
            }
            Err(e) => self.error = e,
        }
    }

    fn spawn_site_research(&mut self) {
        let name = self.site_name.clone();
        let docs = self.site_docs.clone();
        if name.trim().is_empty() {
            self.error = "type the site/app name first, then press Check".into();
            return;
        }
        // Clear stale reports so a previous site's result can never be
        // mistaken for this one's.
        self.site_report.clear();
        self.site_draft = None;
        self.error.clear();
        self.status = format!(
            "🔎 Checking {} for an MCP server… the verdict appears at the top of the report below.",
            name.trim()
        );
        self.spawn("Checking for an MCP server…", move || {
            let r = crate::sites::research_site(&name, &docs);
            JobMsg::SiteResearched(r.report, r.candidate_mcp, r.candidate_docs, r.verdict)
        });
    }

    fn spawn_site_analyze(&mut self) {
        if self.site_mcp.trim().is_empty() {
            // No URL yet but we know the site name: checking IS the useful
            // action ("no MCP url yet" as a dead-end error helped no one).
            if !self.site_name.trim().is_empty() {
                self.spawn_site_research();
            } else {
                self.error =
                    "no MCP url yet — press Check above, or paste an MCP url / command".into();
            }
            return;
        }
        let mcp_url = self.site_mcp.clone();
        let docs = self.site_docs.clone();
        self.site_report.clear();
        self.site_draft = None;
        self.error.clear();
        self.status = "Probing the MCP url and reading the docs… verdict appears at the top of the report below.".into();
        self.spawn("Probing site + reading docs…", move || {
            let plan = crate::analyze_site(&mcp_url, &docs);
            JobMsg::SiteAnalyzed(
                plan.report.clone(),
                Some(SiteDraft {
                    auth: plan.auth,
                    scopes: plan.scopes,
                    report: plan.report,
                    kind: plan.kind,
                    reachable: plan.reachable,
                    guessed: plan.guessed,
                }),
            )
        });
    }

    /// After a preset is added: connect for real and list its tools now, so
    /// "click a preset" ends with a verified tool list (dated today) — or a
    /// plain explanation of the one thing still needed (sign-in / env vars).
    fn spawn_preset_verify(&mut self, bot_name: String, conn_name: String, after_signin: bool) {
        self.preset_report =
            format!("⏳ Verifying {conn_name} on {bot_name}: connecting and listing tools…");
        self.status = format!("✓ {conn_name} added to {bot_name} — verifying its tool list…");
        self.error.clear();
        self.spawn("Verifying tools…", move || {
            match crate::refresh_tool_cache(&bot_name, &conn_name) {
                Ok(n) => {
                    let (names, when) = crate::find_bot(&bot_name)
                        .ok()
                        .and_then(|b| {
                            b.connections
                                .iter()
                                .find(|c| c.name == conn_name)
                                .and_then(|c| c.tool_cache.clone())
                        })
                        .map(|c| {
                            (
                                c.tools
                                    .iter()
                                    .filter_map(|t| {
                                        t.get("name").and_then(|v| v.as_str()).map(|s| s.to_string())
                                    })
                                    .collect::<Vec<_>>(),
                                c.fetched_at,
                            )
                        })
                        .unwrap_or_default();
                    let shown = names.iter().take(12).cloned().collect::<Vec<_>>().join(", ");
                    let more = if names.len() > 12 {
                        format!(" …and {} more", names.len() - 12)
                    } else {
                        String::new()
                    };
                    JobMsg::PresetVerified(format!(
                        "✅ Verified: {conn_name} on {bot_name} — MCP answered, {n} tools cached {when} (fresh today).\nTools: {shown}{more}\nThis bot is ready to use {conn_name} in Ask/Tools/routines."
                    ))
                }
                Err(e) => {
                    let guidance = crate::find_bot(&bot_name)
                        .ok()
                        .and_then(|b| b.connections.iter().find(|c| c.name == conn_name).cloned())
                        .map(|c| {
                            if c.auth == "oauth" {
                                "It needs browser sign-in first: Step 4 (Sign-in) or Connections → Sign in, then press Test. The endpoint is already loaded — no re-adding needed.".to_string()
                            } else if !c.env_names.is_empty() {
                                format!("It needs these env vars set where MCPrs runs: {} — set them, restart MCPrs, then press Test.", c.env_names.join(", "))
                            } else {
                                "Press Test on its card to retry, and check the endpoint/command under Connections → Edit.".to_string()
                            }
                        })
                        .unwrap_or_else(|| "Press Test on its card to retry.".to_string());
                    JobMsg::PresetVerified(format!(
                        "{} {conn_name} to {bot_name} — but the tool list could not be verified yet: {e}\n{guidance}",
                        if after_signin {
                            "⚠ Signed in"
                        } else {
                            "⚠ Added"
                        }
                    ))
                }
            }
        });
    }

    /// Load a preset into the site form buffers (so the URL/command/docs
    /// are visibly loaded, not blank) and clear stale site reports.
    fn load_preset_into_site_form(&mut self, preset_id: &str) {
        if let Some(p) = crate::presets::find(preset_id) {
            self.site_name = p.id.to_string();
            self.site_transport = p.kind.to_string();
            self.site_mcp = if p.kind == "http" {
                p.url.to_string()
            } else {
                p.command.join(" ")
            };
            self.site_docs = p.docs_url.to_string();
        }
        self.site_report.clear();
        self.site_draft = None;
    }

    fn save_site_draft(&mut self) {
        let Some(draft) = self.site_draft.clone() else {
            return;
        };
        let name = self.site_name.trim().to_string();
        if name.is_empty() || self.selected_bot.is_empty() {
            self.error = "site needs a name and a selected bot".into();
            return;
        }
        let plan = crate::sites::SitePlan {
            auth: draft.auth.clone(),
            scopes: draft.scopes.clone(),
            report: draft.report.clone(),
            kind: draft.kind.clone(),
            reachable: draft.reachable,
            guessed: draft.guessed,
        };
        match crate::save_site_confirmed(
            &self.selected_bot,
            &name,
            &self.site_mcp,
            &self.site_docs,
            &plan,
            true,
        ) {
            Ok(report) => {
                self.status = format!("{report}\nNext: Connections → Test / Sign in.");
                self.reload_bots();
            }
            Err(e) => self.error = e,
        }
    }

    fn show_always_on(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Always-on (daemon)");
            ui.label("The daemon holds connections, refreshes logins, and runs due *approved* routines — even with MCPrs closed. While the Mac sleeps nothing runs; missed slots follow each routine's misfire policy after wake.");
            if self.bot().map(|b| b.connections.iter().any(|c| c.auth == "token")).unwrap_or(false) {
                ui.label(RichText::new("⚠ This bot has token-env connection(s): launchd won't provide those env vars, so daemon runs using them may fail login. Browser sign-in (OAuth) connections are unaffected.").color(Color32::from_rgb(232, 180, 90)));
            }
            ui.horizontal(|ui| {
                let bname = self.selected_bot.clone();
                if ui.button("↻ Refresh status").clicked() && !bname.is_empty() {
                    let bchk = bname.clone();
                    self.spawn("Checking daemon…", move || JobMsg::DaemonStatus(crate::daemon_status(&bchk)));
                }
                if ui.button(if self.daemon_confirm { "⚠ Sure — uninstall?" } else { "Turn off" }).clicked() {
                    if self.daemon_confirm {
                        self.status = crate::daemon_uninstall(&bname);
                        self.daemon_confirm = false;
                        let b2 = bname.clone();
                        self.spawn("Refreshing…", move || JobMsg::DaemonStatus(crate::daemon_status(&b2)));
                    } else {
                        self.daemon_confirm = true;
                    }
                }
                if ui.button("Turn on").clicked() && !bname.is_empty() {
                    match crate::daemon_install(&bname) {
                        Ok(r) => {
                            self.status = r;
                            self.spawn("Refreshing…", move || JobMsg::DaemonStatus(crate::daemon_status(&bname)));
                        }
                        Err(e) => self.error = e,
                    }
                }
            });
            ui.separator();
            ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                ui.label(RichText::new(&self.daemon_text).monospace().small());
            });
            ui.separator();
            ui.label("Next runs for this bot:");
            let last_map: HashMap<String, u64> = load("daemon_state.json");
            for r in &self.routines {
                let last_dt = last_map.get(&r.name).and_then(|e| chrono::TimeZone::timestamp_opt(&chrono::Local, *e as i64, 0).single());
                let next = engine::next_run(r, last_dt, engine::now_local()).map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|| "—".into());
                ui.label(format!("{} — {} — next {next} — {}", r.name, engine::describe_schedule(r), if crate::routine_approved(r) { "approved" } else { "needs review (daemon skips)" }));
            }
        });
    }

    fn show_setup(&mut self, ui: &mut egui::Ui) {
        // Completion state (same signals as the Overview checklist).
        let bot_done = !self.bots.is_empty();
        let model_done =
            self.set_kind != "ollama" || (self.models_checked && !self.ollama_models.is_empty());
        let conn_done = self
            .bot()
            .map(|b| {
                b.connections.iter().any(|c| c.tool_cache.is_some())
                    || self.conn_tests.values().any(|v| v.starts_with("ok"))
            })
            .unwrap_or(false);
        let task_done = self.first_move_done || self.tasks_vec.iter().any(|t| t.status == "done");
        // Sign-in is done when nothing needs it, or any OAuth sub-bot holds a token.
        let signin_done = self
            .bot()
            .map(|b| {
                let oauth: Vec<_> = b.connections.iter().filter(|c| c.auth == "oauth").collect();
                oauth.is_empty()
                    || oauth
                        .iter()
                        .any(|c| oauth::storage_status(&home(), &b.name, &c.name) != "none held")
            })
            .unwrap_or(false);
        let done_flags = [
            bot_done,
            model_done,
            conn_done,
            signin_done,
            task_done,
            bot_done && model_done && conn_done,
        ];
        let step_titles = [
            "Your new bot",
            "Model",
            "Connect one thing",
            "Sign-in",
            "First task",
            "Finish",
        ];
        // Sticky header (step chips) + sticky bottom nav: Back/Next are
        // always visible. Previously they sat at the bottom of the scroll
        // content — invisible on long steps (Step 3).
        egui::Panel::top("wiz_head").show(ui, |ui| {
            ui.heading("🤖 Build a bot — step by step");
            ui.label("This is the front door: create a standalone bot, connect ONE thing to it, sign in, test it, draft a first task. The new bot gets only what you add here — your other bots stay untouched. You can leave and come back anytime; progress is computed live.");
            ui.horizontal_wrapped(|ui| {
                for (i, title) in step_titles.iter().enumerate() {
                    let mark = if done_flags[i] { "✓" } else { "○" };
                    let txt = RichText::new(format!("{mark} {}", title))
                        .strong()
                        .color(if i == self.setup_step {
                            self.bot_color()
                        } else if done_flags[i] {
                            Color32::from_rgb(120, 220, 150)
                        } else {
                            Color32::from_rgb(145, 155, 175)
                        });
                    if ui.button(txt).clicked() {
                        self.setup_step = i;
                    }
                    if i + 1 < step_titles.len() {
                        ui.label("→");
                    }
                }
            });
        });
        egui::Panel::bottom("wiz_nav").show(ui, |ui| {
            ui.horizontal(|ui| {
                if self.setup_step > 0 && ui.button("◀ Back").clicked() {
                    self.setup_step -= 1;
                }
                if self.setup_step == 3 && ui.button("Skip sign-in →").clicked() {
                    self.setup_step = 4;
                }
                if self.setup_step < 5 && ui.button(RichText::new("Next ▶").strong()).clicked() {
                    if self.setup_step == 0 && !bot_done {
                        self.error = "Create or pick a bot first.".into();
                    } else {
                        self.setup_step += 1;
                    }
                }
                ui.label(
                    RichText::new(format!("Step {} of 6", self.setup_step + 1))
                        .small()
                        .color(Color32::from_rgb(145, 155, 175)),
                );
                ui.label(
                    RichText::new("· steps are clickable above")
                        .small()
                        .color(Color32::from_rgb(145, 155, 175)),
                );
            });
        });
        ScrollArea::vertical().show(ui, |ui| {
            match self.setup_step {
                0 => {
                    ui.label(RichText::new("Step 1 — Create your new standalone bot").strong().size(16.0));
                    ui.label("A bot package = identity (name, icon, color) + connections + model + daily routines. The id is short and permanent; the display name can change anytime on 🏠 Overview. Everything you add in the following steps lands on THIS new bot only.");
                    egui::CollapsingHeader::new("Working on an existing bot instead? Pick it here")
                        .show(ui, |ui| {
                    if !self.bots.is_empty() {
                        ui.label("Existing bots (click to pick):");
                        ui.horizontal_wrapped(|ui| {
                            for b in self.bots.clone() {
                                let selected = b.name == self.selected_bot;
                                if ui
                                    .selectable_label(selected, format!("{} {} ({})", b.glyph(), b.title(), b.name))
                                    .clicked()
                                    && !selected
                                {
                                    self.selected_bot = b.name.clone();
                                    self.sync_package_editors();
                                    self.selected_routine.clear();
                                    self.selected_task.clear();
                                    self.reload_tasks();
                                    self.reload_routines();
                                    self.daemon_text = crate::daemon_status(&self.selected_bot.clone());
                                    // Existing bot picked in the builder:
                                    // open it (package / ready-to-run page),
                                    // don't stay on the create-a-bot step.
                                    self.screen = Screen::Overview;
                                    self.status = format!(
                                        "Opened {} — what it does, ready-to-run routines, always-on and delete are on this page.",
                                        self.bot().map(|b| b.title()).unwrap_or_default()
                                    );
                                }
                            }
                        });
                    }
                    });
                    ui.horizontal(|ui| {
                        ui.label("New bot id:");
                        ui.add(egui::TextEdit::singleline(&mut self.new_bot_name).hint_text("e.g. demo").desired_width(180.0));
                        if ui.button(RichText::new("Create bot").strong()).clicked() {
                            let name = self.new_bot_name.trim().to_string();
                            if name.is_empty() || name.contains(char::is_whitespace) {
                                self.error = "bot id must be one short word, e.g. demo".into();
                            } else {
                                let mut list = bots();
                                if list.iter().any(|b| b.name == name) {
                                    self.error = format!("bot {name} already exists");
                                } else {
                                    list.push(Bot {
                                        name: name.clone(),
                                        display_name: name.clone(),
                                        icon: "🤖".into(),
                                        color: crate::BOT_COLORS[crate::bot_color_index(&name)].to_string(),
                                        ..Default::default()
                                    });
                                    match save("bots.json", &list) {
                                        Ok(()) => {
                                            self.selected_bot = name.clone();
                                            self.reload_bots();
                                            self.sync_package_editors();
                                            self.reload_tasks();
                                            self.reload_routines();
                                            self.new_bot_name.clear();
                                            self.status = format!("Bot {name} created — Step 2 is the model (Next, or pick a step above).");
                                            self.setup_step = 1;
                                        }
                                        Err(e) => self.error = e,
                                    }
                                }
                            }
                        }
                    });
                }
                1 => {
                    ui.label(RichText::new("Step 2 — Model (local Ollama or hosted API)").strong().size(16.0));
                    ui.label("Local models never leave this Mac. Pick a tool-capable one (qwen3 class) for Ask/routines. Hosted needs an API key in an env var (Settings explains).");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut self.set_kind, "ollama".to_string(), "Local (Ollama)");
                        ui.radio_value(&mut self.set_kind, "openai-compat".to_string(), "Hosted / BYOK");
                    });
                    if self.set_kind == "ollama" {
                        ui.horizontal(|ui| {
                            ui.label("Ollama host:");
                            ui.add(egui::TextEdit::singleline(&mut self.set_host).desired_width(240.0));
                            if ui.button("Load Ollama models").clicked() {
                                let host = self.set_host.clone();
                                self.spawn("Listing Ollama models…", move || {
                                    JobMsg::Models(grok_shared::provider::fetch_ollama_models(&host))
                                });
                            }
                        });
                        ui.label("Model name (type or pick below — Pull downloads it here):");
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.set_model).desired_width(240.0).hint_text("qwen3:8b"));
                            if ui.button("⬇ Pull model").clicked() {
                                self.spawn_model_pull();
                            }
                            if ui
                                .button("✨ qwen3:8b + Pull")
                                .on_hover_text("Recommended tool-capable local model")
                                .clicked()
                            {
                                self.set_model = "qwen3:8b".into();
                                self.spawn_model_pull();
                            }
                        });
                        if !self.ollama_models.is_empty() {
                            ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                                for m in &self.ollama_models {
                                    let mut label = m.name.clone();
                                    if !m.size_label().is_empty() {
                                        label += &format!(" ({})", m.size_label());
                                    }
                                    if m.is_embedding() {
                                        label += " · embedding (not for chat)";
                                    } else if ["qwen3", "qwen2.5", "llama3.1", "llama3.2", "mistral", "devstral", "command-r"].iter().any(|f| m.name.to_lowercase().contains(f)) {
                                        label += " · tool-capable";
                                    }
                                    if ui.selectable_label(self.set_model == m.name, label).clicked() {
                                        self.set_model = m.name.clone();
                                    }
                                }
                            });
                        } else if self.models_checked {
                            ui.label(RichText::new("No models found yet — pull qwen3:8b above, or run `ollama pull qwen3:8b` in a terminal (needs Ollama running: `ollama serve`).").color(Color32::from_rgb(232, 180, 90)));
                        }
                    } else {
                        ui.horizontal(|ui| {
                            ui.label("Base URL:");
                            ui.add(egui::TextEdit::singleline(&mut self.set_base).desired_width(280.0).hint_text("https://api.x.ai/v1"));
                        });
                        ui.horizontal(|ui| {
                            ui.label("Model:");
                            ui.add(egui::TextEdit::singleline(&mut self.set_model).desired_width(200.0));
                            ui.label("Key env var:");
                            ui.add(egui::TextEdit::singleline(&mut self.set_key_env).desired_width(160.0));
                        });
                        ui.label("The key itself comes from that env var in your shell — MCPrs never stores it.");
                    }
                    if ui.button(RichText::new("💾 Save model settings").strong()).clicked() {
                        let ctx = ui.ctx().clone();
                        self.save_settings_from_buffers(&ctx);
                    }
                    ui.label(RichText::new(format!("Effective now: {}", self.effective_provider)).small().color(Color32::from_rgb(145, 155, 175)));
                }
                2 => {
                    ui.label(RichText::new("Step 3 — Connect ONE thing to this bot").strong().size(16.0));
                    if let Some(b) = self.bot().cloned() {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.label(RichText::new(format!(
                                "Building: {} ({}) — anything added on this step lands on THIS bot only. Other bots are untouched.",
                                b.title(),
                                b.name
                            )).strong());
                        });
                    }
                    ui.label("Presets prefill endpoint, auth and env names. Green = official one-click sign-in; amber = community server. The built-in cofi connection needs no account at all.");
                    ui.label(RichText::new("A) Use a popular preset — click it, then we walk you through its sign-in").strong());
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("🧰 cofi (built-in, no account)").clicked() {
                            if let Some(b) = self.bot().cloned() {
                                let _ = b;
                                let mut list = bots();
                                if let Some(bb) = list.iter_mut().find(|b| b.name == self.selected_bot) {
                                    if !bb.connections.iter().any(|c| c.name == "cofi") {
                                        bb.connections.push(crate::Conn {
                                            name: "cofi".into(),
                                            kind: "cofi".into(),
                                            auth: "none".into(),
                                            ..Default::default()
                                        });
                                        let _ = save("bots.json", &list);
                                        self.reload_bots();
                                        self.spawn_preset_verify(
                                            self.selected_bot.clone(),
                                            "cofi".into(),
                                            false,
                                        );
                                    } else {
                                        self.status = "cofi is already connected.".into();
                                    }
                                }
                            }
                        }
                        for preset in crate::presets::PRESETS {
                            let label = format!("{} {}", preset.icon, preset.name);
                            if ui
                                .button(RichText::new(label).color(c32_of_hex(preset.tier.color_hex())))
                                .on_hover_text(format!("{} — {}", preset.tier.label(), preset.notes))
                                .clicked()
                            {
                                let pid = preset.id.to_string();
                                match crate::presets::add_preset(&self.selected_bot.clone(), &pid) {
                                    Ok(_msg) => {
                                        // Loaded (endpoint/command/docs fill
                                        // the form below) + verified now —
                                        // no guessing, tools list dated today.
                                        self.load_preset_into_site_form(&pid);
                                        self.preset_report.clear();
                                        self.reload_bots();
                                        self.spawn_preset_verify(
                                            self.selected_bot.clone(),
                                            pid.clone(),
                                            false,
                                        );
                                    }
                                    Err(e) => self.error = e,
                                }
                            }
                        }
                    });
                    if !self.preset_report.is_empty() {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            show_report_text(ui, &self.preset_report.clone());
                        });
                    }
                    ui.separator();
                    ui.label(RichText::new("B) Connect your own site or app — we'll check whether it has MCP").strong().size(15.0));
                    ui.label("Want to connect to ABC (a site, shop, game, your own tool…)? Type its name, add its docs/website URL if you have it, and press Check. MCPrs searches your local notes + the web + the docs page and asks the model what it finds. Anything found is UNVERIFIED until Analyze probes it. If nothing is found, we'll say so plainly and ask you for the MCP url instead.");
                    egui::Grid::new("wiz_site_grid").num_columns(2).show(ui, |ui| {
                        ui.label("Site/app name:");
                        ui.add(egui::TextEdit::singleline(&mut self.site_name).desired_width(260.0).hint_text("e.g. ABC"));
                        ui.end_row();
                        ui.label("Transport:");
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.site_transport, "http".to_string(), "HTTP MCP url");
                            ui.radio_value(&mut self.site_transport, "stdio".to_string(), "Local command");
                        });
                        ui.end_row();
                        if self.site_transport == "http" {
                            ui.label("MCP url:");
                            ui.add(egui::TextEdit::singleline(&mut self.site_mcp).desired_width(340.0).hint_text("filled by Check, or paste one"));
                            ui.end_row();
                        } else {
                            ui.label("Command:");
                            ui.add(egui::TextEdit::singleline(&mut self.site_mcp).desired_width(340.0).hint_text("npx -y some-mcp-server"));
                            ui.end_row();
                        }
                        ui.label("Docs/website url (optional):");
                        ui.add(egui::TextEdit::singleline(&mut self.site_docs).desired_width(340.0));
                        ui.end_row();
                    });
                    ui.horizontal(|ui| {
                        if ui.button("🔎 Check for an MCP server").clicked() {
                            self.spawn_site_research();
                        }
                        if ui.button("🔍 Analyze site (probe it)").clicked() {
                            self.spawn_site_analyze();
                        }
                    });
                    if !self.site_report.is_empty() {
                        ui.label(RichText::new("Report — verdict first, evidence collapsed below:").strong());
                        show_report_text(ui, &self.site_report.clone());
                        if self.site_draft.is_some()
                            && ui.button(RichText::new("💾 Save connection for this bot").strong()).clicked()
                        {
                            self.save_site_draft();
                        }
                    }
                    if let Some(bot) = self.bot().cloned() {
                        ui.separator();
                        ui.label(RichText::new("Sub-bots on this bot — one per connection. Each does its own job; Ask and routines use each sub-bot's tools.").strong());
                        ui.label("Walk through each one: read what it's for, sign in / set its env vars if needed, press Test to verify its tools. ✕ Remove detaches it from this bot only.");
                        for conn in &bot.connections {
                            let cname = conn.name.clone();
                            let bname = bot.name.clone();
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(format!("🧩 {} — sub-bot", conn.name)).strong());
                                    ui.label(format!("{} · {}", conn.kind, if conn.auth.is_empty() { "no login" } else { &conn.auth }));
                                    if conn.tool_cache.as_ref().map(|c| crate::tool_cache_is_stale(&c.fetched_at)).unwrap_or(false) {
                                        ui.label(RichText::new("⚠ tool list stale — press Test").color(Color32::from_rgb(232, 180, 90)).strong());
                                    }
                                });
                                ui.label(conn_role_line(conn));
                                ui.label(RichText::new(conn_status_line(conn)).strong());
                                if conn.tool_cache.is_some() {
                                    if let Some((title, _)) = crate::presets::first_move(&conn.name) {
                                        ui.label(RichText::new(format!("First move (Step 5): {title}")).small());
                                    }
                                }
                                if let Some(cache) = &conn.tool_cache {
                                    let names: Vec<String> = cache.tools.iter().filter_map(|t| t.get("name").and_then(|v| v.as_str()).map(|s| s.to_string())).take(8).collect();
                                    if !names.is_empty() {
                                        ui.label(RichText::new(format!("Tools: {}…", names.join(", "))).small());
                                    }
                                }
                                if !conn.env_names.is_empty() {
                                    ui.label(RichText::new(format!("Env vars it needs: {}", conn.env_names.join(", "))).small());
                                }
                                if conn.auth == "oauth" {
                                    ui.label(RichText::new(format!("Sign-in: {}", oauth::storage_status(&home(), &bname, &cname))).small());
                                }
                                ui.horizontal(|ui| {
                                    let b2 = bname.clone();
                                    let c2 = cname.clone();
                                    if ui.button("Test").clicked() {
                                        self.spawn("Testing connection…", move || {
                                            let res = match crate::refresh_tool_cache(&b2, &c2) {
                                                Ok(n) => format!("ok — {n} tool(s) cached"),
                                                Err(e) => format!("FAILED: {e}"),
                                            };
                                            JobMsg::TestConn(c2, res)
                                        });
                                    }
                                    if conn.auth == "oauth" {
                                        let b3 = bname.clone();
                                        let c3 = cname.clone();
                                        let url = conn.url.clone().unwrap_or_default();
                                        let cid = conn.client_id.clone();
                                        let cenv = conn.client_secret_env.clone();
                                        if ui.button("Sign in / re-sign-in").clicked() {
                                            self.spawn("Waiting for browser sign-in…", move || {
                                                JobMsg::LoginDone(b3.clone(), c3.clone(), oauth::login_full(&home(), &b3, &c3, &url, if cid.is_empty() { None } else { Some(&cid) }, if cenv.is_empty() { None } else { Some(&cenv) }).unwrap_or_else(|e| format!("Sign-in failed: {e}")))
                                            });
                                        }
                                    }
                                    let confirming = self.wiz_remove_confirm == cname;
                                    if ui.button(if confirming { format!("⚠ Sure — remove {cname}?") } else { format!("✕ Remove {cname}") }).clicked() {
                                        if confirming {
                                            self.remove_connection(&bname.clone(), &cname.clone());
                                        } else {
                                            self.wiz_remove_confirm = cname.clone();
                                        }
                                    }
                                    if confirming && ui.button("Keep it").clicked() {
                                        self.wiz_remove_confirm.clear();
                                    }
                                });
                            });
                            ui.add_space(4.0);
                        }
                    }
                }
                3 => {
                    ui.label(RichText::new("Step 4 — Sign in (only for browser-sign-in connections)").strong().size(16.0));
                    ui.label("Skippable: you can sign in later from Connections. Community servers with env keys sign in on their own terms (see the preset notes in Step 3).");
                    if let Some(bot) = self.bot().cloned() {
                        let mut any_oauth = false;
                        for conn in &bot.connections {
                            if conn.auth == "oauth" {
                                any_oauth = true;
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&conn.name).strong());
                                    ui.label(RichText::new(oauth::storage_status(&home(), &bot.name, &conn.name)).small());
                                    if let Some(cache) = &conn.tool_cache {
                                        ui.label(RichText::new(format!("✓ {} tools verified · {}", cache.tools.len(), crate::tool_cache_age_note(&cache.fetched_at))).small().color(if crate::tool_cache_is_stale(&cache.fetched_at) { Color32::from_rgb(232, 180, 90) } else { Color32::from_rgb(120, 220, 150) }));
                                    }
                                    let bname = bot.name.clone();
                                    let cname = conn.name.clone();
                                    let url = conn.url.clone().unwrap_or_default();
                                    let cid = conn.client_id.clone();
                                    let cenv = conn.client_secret_env.clone();
                                    if ui.button("Sign in / re-sign-in").clicked() {
                                        self.spawn("Waiting for browser sign-in…", move || {
                                            JobMsg::LoginDone(bname.clone(), cname.clone(), oauth::login_full(&home(), &bname, &cname, &url, if cid.is_empty() { None } else { Some(&cid) }, if cenv.is_empty() { None } else { Some(&cenv) }).unwrap_or_else(|e| format!("Sign-in failed: {e}")))
                                        });
                                    }
                                });
                            }
                        }
                        if !any_oauth {
                            ui.label("No browser-sign-in connections on this bot — nothing to do here. Skip to the next step.");
                        }
                    }
                }
                4 => {
                    ui.label(RichText::new("Step 5 — Your bot's first move, per connected sub-bot").strong().size(16.0));
                    ui.label("Your bot is connected and knows its tools — start with the most obvious move for each verified sub-bot. No guessing what's next: each card below is ready to go.");
                    if let Some(bot) = self.bot().cloned() {
                        let topic = engine::rotating_topic(&bot.topics, engine::now_local().format("%j").to_string().parse::<u32>().unwrap_or(0));
                        let focus = if bot.daily_focus.is_empty() { bot.tagline.clone() } else { bot.daily_focus.clone() };
                        if bot.connections.is_empty() {
                            ui.label("No connections yet — Step 3 connects one.");
                        }
                        for conn in &bot.connections {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.label(RichText::new(format!("🧩 {} — sub-bot", conn.name)).strong());
                                if conn.tool_cache.is_none() {
                                    ui.label("○ Not verified yet — Step 3 Test (and Step 4 sign-in) unlocks its first move here.");
                                    if ui.button("Go to Step 3").clicked() {
                                        self.setup_step = 2;
                                    }
                                } else if conn.name == "suno" {
                                    ui.label("🎵 Create your first song — say what it's about (include language here too), add a style, generate it:");
                                    ui.add(egui::TextEdit::singleline(&mut self.song_desc).desired_width(420.0).hint_text("e.g. a love song about an older couple"));
                                    ui.horizontal(|ui| {
                                        ui.add(egui::TextEdit::singleline(&mut self.song_style).desired_width(300.0).hint_text("style + language: Colombian salsa, sung in Spanish"));
                                        ui.checkbox(&mut self.song_publish, "publish when done");
                                    });
                                    ui.label(RichText::new("Suno's simple mode has no separate style slot — your style/language words are woven into the description Suno receives, and Suno writes lyrics + style from that.").small());
                                    if ui.button(RichText::new("🎵 Create song").strong()).clicked() {
                                        self.create_song(false);
                                    }
                                    if !self.song_output.is_empty() {
                                        let ids = crate::clip_ids(&self.song_output);
                                        ui.label(RichText::new(format!("✓ {}", first_line(&self.song_output))).strong());
                                        if !ids.is_empty() {
                                            ui.label(format!("Song id(s): {}", ids.join(", ")));
                                        }
                                        if ui.button("Open 🎵 Songs (library auto-refreshed)").clicked() {
                                            self.screen = Screen::Songs;
                                        }
                                    }
                                } else {
                                    let (title, tmpl) = crate::presets::first_move(&conn.name).unwrap_or(("💬 Try it by asking", "What can you do with {conn}? List the {conn} tools you have, then do the most obvious useful first thing with them."));
                                    let prompt = tmpl.replace("{topic}", &topic).replace("{focus}", &focus).replace("{conn}", &conn.name);
                                    ui.label(RichText::new(title).strong());
                                    ui.label(format!("Ask your bot: “{prompt}”"));
                                    ui.label("The model plans the tool calls from this sub-bot's real tools — you just talk it through.");
                                    if ui.button(RichText::new("💬 Ask my bot this").strong()).clicked() {
                                        self.ask_input = prompt.clone();
                                        self.screen = Screen::Ask;
                                    }
                                }
                            });
                            ui.add_space(4.0);
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new("Or draft a document task (no connection needed)").strong());
                    ui.label("The zero-setup path: the bot writes it, you copy/print/email it from the share menu in ✅ Tasks.");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.task_title).hint_text("e.g. Email Ana about the launch").desired_width(280.0));
                        egui::ComboBox::from_id_salt("wiz_task_kind")
                            .selected_text(self.task_kind.clone())
                            .show_ui(ui, |ui| {
                                for k in crate::tasks::KINDS {
                                    ui.selectable_value(&mut self.task_kind, k.to_string(), format!("{} {}", kind_icon(k), k));
                                }
                            });
                        ui.checkbox(&mut self.task_research, "research the web");
                    });
                    ui.add(egui::TextEdit::multiline(&mut self.task_instructions).desired_rows(3).desired_width(f32::INFINITY).hint_text("Instructions: who it's for, tone, facts, length…"));
                    if ui.button(RichText::new("🤖 Create + draft it").strong()).clicked() {
                        let title = self.task_title.trim().to_string();
                        if title.is_empty() {
                            self.error = "task needs a title".into();
                        } else {
                            match crate::tasks::create_task(&self.selected_bot.clone(), &title, &self.task_kind.clone(), self.task_instructions.trim(), self.task_research, "") {
                                Ok(task) => {
                                    self.selected_task = task.id.clone();
                                    self.reload_tasks();
                                    let tid = task.id.clone();
                                    self.spawn("Drafting…", move || match crate::tasks::execute_task(&tid) {
                                        Ok(done) => JobMsg::TaskDone(format!("Drafted “{}” [{}].", done.title, done.status)),
                                        Err(e) => JobMsg::TaskDone(format!("Drafting failed: {e}")),
                                    });
                                }
                                Err(e) => self.error = e,
                            }
                        }
                    }
                    if task_done {
                        ui.label(RichText::new("✓ First move/task done — see ✅ Tasks, 🎵 Songs or 💬 Ask.").color(Color32::from_rgb(120, 220, 150)));
                    }
                }
                _ => {
                    ui.label(RichText::new("Step 6 — Finish").strong().size(16.0));
                    let rows: [(&str, bool, &str); 4] = [
                        ("Bot package", bot_done, "🏠 Bot package"),
                        ("Model ready", model_done, "⚙ Settings"),
                        ("Connection tested", conn_done, "🔌 Connections"),
                        ("First task or move done", task_done, "✅ Tasks / 🎵 Songs / 💬 Ask"),
                    ];
                    for (label, done, panel) in rows {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(if done { "✓" } else { "○" }).color(if done { Color32::from_rgb(120, 220, 150) } else { Color32::from_rgb(145, 155, 175) }).strong());
                            ui.label(label);
                            ui.label(RichText::new(panel).small().color(Color32::from_rgb(145, 155, 175)));
                        });
                    }
                    if let Some(b) = self.bot().cloned() {
                        ui.add_space(6.0);
                        ui.label(RichText::new(format!("Sub-bots on {} ({}):", b.title(), b.name)).strong());
                        if b.connections.is_empty() {
                            ui.label("None yet — Step 3 adds one.");
                        }
                        for conn in &b.connections {
                            ui.label(format!(
                                "🧩 {} — {}",
                                conn.name,
                                conn_status_line(conn)
                            ));
                        }
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("🗓 Turn on always-on (daemon)").clicked() && !self.selected_bot.is_empty() {
                            match crate::daemon_install(&self.selected_bot.clone()) {
                                Ok(r) => self.status = r,
                                Err(e) => self.error = e,
                            }
                        }
                        if ui.button(RichText::new("🏠 Open Bot package").strong()).clicked() {
                            self.screen = Screen::Overview;
                        }
                    });
                    ui.label("Always-on runs approved routines from a macOS LaunchAgent, even with MCPrs closed. Nothing runs while the Mac sleeps.");
                }
            }
        });
    }

    fn show_help(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("❓ Help — MCPrs shortcuts & concepts");
            let section = |ui: &mut egui::Ui, title: &str, body: &[&str]| {
                ui.add_space(8.0);
                ui.label(RichText::new(title).strong().size(16.0).color(self.bot_color()));
                for line in body {
                    ui.label(*line);
                }
            };
            section(ui, "⌨ Keyboard shortcuts", &[
                "Cmd/Ctrl + 1…9 — jump to Bot package, Ask, Tasks, Connections, Tools, Songs, Routines, Runs, Settings",
                "Cmd/Ctrl + , — Settings",
                "Cmd/Ctrl + + / − / 0 — zoom the whole UI (egui default)",
                "Esc closes menus; scroll everywhere works with mouse/trackpad.",
            ]);
            section(ui, "🚀 First success (no account needed)", &[
                "Follow the checklist on 🏠 Bot package: create a bot → model ready (Settings; pull one in-app if needed) → draft a task in ✅ Tasks.",
                "Tasks draft with your local or hosted model, then ⬆ Share / send… copies, saves (.md/.html/.docx/.pptx/.xlsx/.csv), prints, or emails it — your OS apps do the sending, no platform OAuth.",
            ]);
            section(ui, "🎨 Bot packages", &[
                "Each bot has a display name, icon, identity color, tagline, system prompt, daily focus and rotating topics. Everything saves via 💾 Save package (topics included — watch for ● unsaved changes). Pause stops its daemon routines.",
            ]);
            section(ui, "🔌 Connections & presets", &[
                "Popular presets are one click in Connections. Green tier = official hosted sign-in (click Sign in). Amber community servers run locally via npx/uvx and need env vars named on their card. Test caches the tool schemas for instant offline planning.",
                "Token-env connections read the token from your shell environment — the always-on daemon (launchd) won't have it, so prefer browser sign-in for anything unattended.",
            ]);
            section(ui, "🔁 Routines & approval", &[
                "Steps are tool calls (templates like {{steps.draft.output}}, {{bot.topic}}, {{bot.daily_focus}}) or LLM drafts. ⚠ Needs review means the daemon skips the routine until you press Approve — any edit flips it back, by design.",
                "Use 🔍 Dry-run before approving: it renders everything and verifies connection/tool wiring without calling anything.",
            ]);
            section(ui, "📅 Calendar", &[
                "Overview → ⬇ Export .ics calendar writes a calendar of your routines + recent runs: import it once on iOS/Android/Windows. Settings → Serve calendar feed gives a subscription URL (keep it secret) that the always-on daemon serves on your LAN.",
            ]);
            section(ui, "🛠 Troubleshooting", &[
                "Ollama not responding? Start it with `ollama serve`, check Settings → Load Ollama models. A configured-but-missing model falls back to an installed chat model (warning shown in Settings).",
                "Token stored: 'file fallback' in Connections means the macOS Keychain was unavailable; the token sits in a 0600 file — still never printed. Re-running Sign in re-offers Keychain storage.",
                "Daemon logs and state live in ~/.grok-connect-bot (Settings → Open). CLI doctor: mcprs doctor <bot>. Full docs: README + docs/ in the repo.",
            ]);
        });
    }

    fn spawn_model_pull(&mut self) {
        let model = self.set_model.trim().to_string();
        if model.is_empty() {
            self.error = "Type a model name first (e.g. qwen3:8b), then Pull.".into();
            return;
        }
        self.pull_cancel.store(false, Ordering::SeqCst);
        let cancel = self.pull_cancel.clone();
        let host = self.set_host.trim_end_matches('/').to_string();
        self.spawn_streaming("Pulling model…", move |progress| {
            use std::io::{BufRead, BufReader};
            match ureq::post(&format!("{host}/api/pull"))
                .timeout(std::time::Duration::from_secs(3600))
                .send_json(serde_json::json!({"model": model, "stream": true}))
            {
                Ok(resp) => {
                    let mut reader = BufReader::new(resp.into_reader());
                    let mut line = String::new();
                    let mut last_msg = String::new();
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) => break,
                            Ok(_) => {
                                if cancel.load(Ordering::SeqCst) {
                                    let _ = progress
                                        .send(JobMsg::ModelPullDone("Pull cancelled.".into()));
                                    return;
                                }
                                if let Ok(v) =
                                    serde_json::from_str::<serde_json::Value>(line.trim())
                                {
                                    let st = v.get("status").and_then(|s| s.as_str()).unwrap_or("");
                                    let total =
                                        v.get("total").and_then(|x| x.as_u64()).unwrap_or(0);
                                    let done =
                                        v.get("completed").and_then(|x| x.as_u64()).unwrap_or(0);
                                    let pct = done
                                        .checked_mul(100)
                                        .and_then(|n| n.checked_div(total))
                                        .map(|p| format!(" {p}%"))
                                        .unwrap_or_default();
                                    let msg = format!("Pulling {model}: {st}{pct}");
                                    if msg != last_msg {
                                        let _ = progress.send(JobMsg::Progress(msg.clone()));
                                        last_msg = msg;
                                    }
                                }
                            }
                            Err(e) => {
                                let _ = progress
                                    .send(JobMsg::ModelPullDone(format!("Pull failed: {e}")));
                                return;
                            }
                        }
                    }
                    let _ = progress.send(JobMsg::ModelPullDone(format!(
                        "Pulled {model} — refreshing model list."
                    )));
                }
                Err(e) => {
                    let _ = progress.send(JobMsg::ModelPullDone(format!(
                        "Pull failed ({host}): {e}. Is Ollama running? Start it with: ollama serve"
                    )));
                }
            }
        });
    }

    fn save_settings_from_buffers(&mut self, ctx: &Context) {
        let cur = load_settings();
        let token = if self.set_feed {
            crate::ensure_calendar_token()
        } else {
            cur.calendar_token.clone()
        };
        let s = Settings {
            version: 2,
            provider_kind: self.set_kind.clone(),
            provider_host: self.set_host.clone(),
            provider_base_url: self.set_base.clone(),
            model: self.set_model.clone(),
            api_key_env: self.set_key_env.clone(),
            default_bot: self.selected_bot.clone(),
            notifications: self.set_notifications,
            theme: self.set_theme.clone(),
            font_scale: self.set_font_scale,
            calendar_feed: self.set_feed,
            calendar_port: self.set_feed_port.trim().parse().unwrap_or(8787),
            calendar_token: token,
        };
        match save_settings(&s) {
            Ok(()) => {
                apply_appearance(ctx, &self.set_theme, self.set_font_scale);
                self.effective_provider = provider_config().describe();
                self.status = format!("Settings saved. Effective: {}", self.effective_provider);
            }
            Err(e) => self.error = e,
        }
    }

    fn show_settings(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Settings — model & provider");
            ui.label(format!("Effective now: {}", self.effective_provider));
            ui.label(
                "Keys are read from your environment by name only — MCPrs never stores a key.",
            );
            ui.label(
                RichText::new("Precedence: settings.json (below) wins over OLLAMA_HOST / GROK_ASK_MODEL env vars for provider fields.")
                    .small()
                    .color(Color32::from_rgb(145, 155, 175)),
            );
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.set_kind, "ollama".to_string(), "Local (Ollama)");
                ui.radio_value(
                    &mut self.set_kind,
                    "openai-compat".to_string(),
                    "Hosted / BYOK (OpenAI-compatible)",
                );
            });
            egui::Grid::new("settings_grid")
                .num_columns(2)
                .show(ui, |ui| {
                    if self.set_kind == "ollama" {
                        ui.label("Ollama host:");
                        ui.add(egui::TextEdit::singleline(&mut self.set_host).desired_width(280.0));
                        ui.end_row();
                    } else {
                        ui.label("Base URL:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.set_base)
                                .desired_width(320.0)
                                .hint_text("https://api.x.ai/v1"),
                        );
                        ui.end_row();
                        ui.label("Key env var:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.set_key_env).desired_width(180.0),
                        );
                        ui.end_row();
                    }
                    ui.label("Model:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.set_model).desired_width(240.0),
                        );
                        if self.set_kind == "ollama" && ui.button("Load Ollama models").clicked() {
                            let host = self.set_host.clone();
                            self.spawn("Listing Ollama models…", move || {
                                JobMsg::Models(grok_shared::provider::fetch_ollama_models(&host))
                            });
                        }
                        if self.set_kind == "ollama" && ui.button("⬇ Pull model").clicked() {
                            self.spawn_model_pull();
                        }
                        if self.set_kind == "ollama"
                            && ui
                                .button("✨ Use qwen3:8b + Pull")
                                .on_hover_text("Recommended tool-capable local model for Ask/routines")
                                .clicked()
                        {
                            self.set_model = "qwen3:8b".into();
                            self.spawn_model_pull();
                        }
                    });
                    ui.end_row();
                });
            if self.set_kind == "ollama" && !self.ollama_models.is_empty() {
                egui::ComboBox::from_id_salt("model_catalog")
                    .selected_text(if self.set_model.is_empty() {
                        "pick a model…".to_string()
                    } else {
                        self.set_model.clone()
                    })
                    .show_ui(ui, |ui| {
                        for m in &self.ollama_models {
                            let mut label = if m.size_label().is_empty() {
                                m.name.clone()
                            } else {
                                format!("{} ({})", m.name, m.size_label())
                            };
                            if m.is_embedding() {
                                label += " · embedding (not for chat)";
                            } else if ["qwen3", "qwen2.5", "llama3.1", "llama3.2", "mistral", "devstral", "command-r"]
                                .iter()
                                .any(|f| m.name.to_lowercase().contains(f))
                            {
                                label += " · tool-capable";
                            }
                            ui.selectable_value(&mut self.set_model, m.name.clone(), label);
                        }
                    });
            }
            ui.horizontal(|ui| {
                ui.label("Theme:");
                egui::ComboBox::from_id_salt("theme_picker")
                    .selected_text(self.set_theme.clone())
                    .show_ui(ui, |ui| {
                        for th in ["dark", "light", "system"] {
                            ui.selectable_value(&mut self.set_theme, th.to_string(), th);
                        }
                    });
                ui.label("UI scale:");
                ui.add(egui::Slider::new(&mut self.set_font_scale, 0.85..=1.45).text("font size"));
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.set_notifications, "Notify when a routine finishes or fails (macOS/Linux)");
                ui.checkbox(&mut self.set_feed, "Serve calendar feed (.ics subscription URL)");
                ui.label("port:");
                ui.add(egui::TextEdit::singleline(&mut self.set_feed_port).desired_width(70.0));
            });
            if self.set_feed {
                match crate::calendar_feed_url(&self.selected_bot.clone()) {
                    Some(url) => {
                        ui.label(RichText::new(format!("Feed URL (keep secret — anyone with it can read this bot's calendar): {url}")).small().monospace());
                        if ui.button("📋 Copy feed URL").clicked() {
                            ui.ctx().copy_text(url);
                            self.status = "Feed URL copied.".into();
                        }
                    }
                    None => {
                        ui.label(RichText::new("Feed URL appears after Save (a token is generated then). The daemon serves it only while always-on is running.").small().color(Color32::from_rgb(145, 155, 175)));
                    }
                }
            }
            if self.set_kind == "ollama"
                && self.models_checked
                && !self.set_model.trim().is_empty()
                && !self.ollama_models.is_empty()
                && !self.ollama_models.iter().any(|m| m.name == self.set_model.trim())
            {
                ui.label(
                    RichText::new(format!(
                        "⚠ Configured model '{}' isn't installed — the app will fall back to an installed chat model. Pull it above or pick one from the list.",
                        self.set_model.trim()
                    ))
                    .color(Color32::from_rgb(232, 180, 90)),
                );
            }
            if ui
                .button(RichText::new("💾 Save settings").strong())
                .clicked()
            {
                let ctx = ui.ctx().clone();
                self.save_settings_from_buffers(&ctx);
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(format!("State folder: {}", home().display()));
                if ui.button("📂 Open").clicked() {
                    if let Err(e) = open_with_os(&home()) {
                        self.error = e;
                    }
                }
                if ui.button("⬇ Export state (.zip)").clicked() {
                    let path = home().join("exports").join("mcprs-state.zip");
                    match crate::export_state_zip(&path) {
                        Ok(w) => self.status = format!("State exported → {} (OAuth tokens are never included).", w.display()),
                        Err(e) => self.error = e,
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Import state zip:");
                ui.add(egui::TextEdit::singleline(&mut self.state_import_path).hint_text("/path/to/mcprs-state.zip").desired_width(320.0));
                if ui.button("⬆ Import").clicked() {
                    let path = self.state_import_path.trim().to_string();
                    match crate::import_state_zip(std::path::Path::new(&path)) {
                        Ok(msg) => {
                            self.status = format!("{msg} Restart the daemon to pick up imported routines.");
                            self.reload_bots();
                            self.sync_package_editors();
                            self.reload_tasks();
                            self.reload_routines();
                        }
                        Err(e) => self.error = e,
                    }
                }
            });
            ui.label(
                "Ollama not responding? Start it with `ollama serve`, then Load Ollama models.",
            );
        });
    }
}

fn open_with_os(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(path).spawn();
    #[cfg(target_os = "linux")]
    let r = std::process::Command::new("xdg-open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(path)
        .spawn();
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let r: Result<std::process::Child, std::io::Error> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "no opener on this platform",
    ));
    r.map(|_| ()).map_err(|e| format!("could not open: {e}"))
}

fn open_url_os(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(url)
        .spawn();
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let r: Result<std::process::Child, std::io::Error> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "no opener on this platform",
    ));
    r.map(|_| ()).map_err(|e| format!("could not open: {e}"))
}

fn kind_icon(kind: &str) -> &'static str {
    match kind {
        "email" => "✉️",
        "report" => "📊",
        "info" => "ℹ️",
        "doc" => "📄",
        "slides" => "🎞",
        "sheet" => "📈",
        _ => "📝",
    }
}

fn add_inline(ui: &mut egui::Ui, text: &str) {
    let mut rest = text;
    let mut bold = false;
    loop {
        match rest.find("**") {
            Some(i) => {
                let seg = &rest[..i];
                if bold {
                    ui.label(RichText::new(seg.replace('`', "")).strong());
                } else {
                    ui.label(seg.replace('`', ""));
                }
                bold = !bold;
                rest = &rest[i + 2..];
            }
            None => {
                if bold {
                    ui.label(RichText::new(rest.replace('`', "")).strong());
                } else {
                    ui.label(rest.replace('`', ""));
                }
                break;
            }
        }
    }
}

fn render_md(ui: &mut egui::Ui, md: &str, accent: Color32) {
    let mut in_code = false;
    for line in md.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            ui.label(
                RichText::new(line)
                    .monospace()
                    .small()
                    .color(Color32::from_rgb(170, 178, 195)),
            );
            continue;
        }
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            let size = match hashes {
                1 => 21.0,
                2 => 17.0,
                _ => 15.0,
            };
            ui.label(
                RichText::new(t[hashes..].trim().replace('*', ""))
                    .strong()
                    .size(size)
                    .color(accent),
            );
            continue;
        }
        if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            ui.horizontal(|ui| {
                ui.label(RichText::new("• ").color(accent));
                ui.vertical(|ui| add_inline(ui, b));
            });
            continue;
        }
        ui.horizontal_wrapped(|ui| add_inline(ui, t));
    }
}

/// What a connection (a bot's sub-bot) is for, in one line.
fn conn_role_line(conn: &Conn) -> String {
    if conn.name == "cofi" {
        return "Built-in: your local notes (kb), web search/read, and asking the model. No account.".into();
    }
    if let Some(p) = crate::presets::find(&conn.name) {
        return p.notes.chars().take(200).collect();
    }
    if let Some(d) = &conn.docs_url {
        return format!("Docs: {d}");
    }
    "A tool server this bot can call in Ask and routines after Test.".into()
}

/// One-line verified/pending state for a sub-bot.
fn conn_status_line(conn: &Conn) -> String {
    if let Some(cache) = &conn.tool_cache {
        format!(
            "✓ tools verified — {} tools · {}",
            cache.tools.len(),
            crate::tool_cache_age_note(&cache.fetched_at)
        )
    } else if conn.auth == "oauth" {
        "○ added, endpoint loaded — needs sign-in (Step 4), then Test".into()
    } else if !conn.env_names.is_empty() {
        format!(
            "○ added — needs env vars {}, then Test",
            conn.env_names.join(", ")
        )
    } else {
        "○ added — press Test to list its tools".into()
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").trim().to_string()
}

/// Render a site/preset report verdict-first at normal size; the evidence
/// section (if present) collapses into small monospace details. Burying
/// the verdict at the end of a small monospace dump was the top user
/// complaint in photo testing.
fn show_report_text(ui: &mut egui::Ui, report: &str) {
    let (head, evidence) = match report.split_once("\nEvidence (details):") {
        Some((h, e)) => (h, Some(e)),
        None => (report, None),
    };
    for (i, line) in head.lines().enumerate() {
        if i == 0 {
            ui.label(RichText::new(line).strong());
        } else {
            ui.label(line);
        }
    }
    if let Some(ev) = evidence {
        egui::CollapsingHeader::new("Evidence the Check looked at (details)").show(ui, |ui| {
            ui.label(RichText::new(ev.trim()).monospace().small());
        });
    }
}

fn apply_appearance(ctx: &Context, theme: &str, font_scale: f32) {
    // font_scale is a zoom relative to the display's native scale (2.0 on
    // Retina). set_pixels_per_point(1.0) here forced zoom 0.5 on Retina,
    // rendering the whole UI at half size.
    let zoom = if font_scale <= 0.0 { 1.2 } else { font_scale };
    ctx.set_zoom_factor(zoom);
    let light = match theme {
        "light" => true,
        "system" => ctx.system_theme() == Some(egui::Theme::Light),
        _ => false,
    };
    ctx.set_visuals(if light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    });
}

pub fn run(initial_bot: Option<String>) -> Result<(), Box<dyn Error>> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("MCPrs")
            .with_inner_size([1280.0, 840.0])
            .with_min_inner_size([760.0, 520.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "MCPrs",
        options,
        Box::new(move |cc| Ok(Box::new(McprsApp::new(cc, initial_bot)))),
    )
    .map_err(|e| Box::new(e) as Box<dyn Error>)
}
