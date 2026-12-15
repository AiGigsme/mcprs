# Changelog

## 1.7.0 — Build-a-bot wizard, Retina scale, first moves, song style fix
User-test-driven iteration (2026-12-14, every item below was found by clicking through the app and reporting what broke):
- **Retina UI scale fix:** appearance used `set_pixels_per_point(1.0)`, which is zoom 0.5 on Retina (native 2.0) — the whole UI rendered at half size. Now `set_zoom_factor` (relative to native) with default 1.2; the Settings UI-scale slider is relative too.
- **🤖 Build a bot is the front door:** first sidebar item + top-bar "New bot" button. Step 1 creates a standalone bot (existing-bots picker collapsed; creating auto-advances). Step 3 banners the bot being built and adds **B) Connect your own site**: name + docs URL → 🔎 Check searches local notes (name-mention filtered) + web (bot-challenge pages counted as no-results) + docs + one model pass, verdict first with evidence collapsed; found candidates are UNVERIFIED until Analyze probes them, not-found says plainly to provide the MCP url. Generic MCP research also gained a Check button in ➕ Add a site.
- **Preset clicks no longer add silently (Connections):** a preset click now opens a confirmation naming the target bot, endpoint/command, and sign-in/env needs, with "Build a new bot instead". In the wizard, a preset click loads endpoint/command/docs into the form and immediately verifies the tool list (dated today, tool names shown) — or explains the one missing thing (browser sign-in / env vars).
- **Tool-list age:** every cached list shows its age on Connections cards, wizard Step 3, and doctor; lists over ~6 months are flagged stale ("over 6 months, refresh it").
- **Sticky wizard navigation + truthful chips:** step chips pinned on top, Back/Next/Skip pinned at the bottom (previously buried at scroll-bottom). Sign-in completion now auto-verifies that sub-bot's tools; Sign-in/Finish chips reflect real state instead of hardcoded values.
- **Sub-bots:** Step 3 shows one card per connection — what it's for, verified/sign-in/env status, its tools with dates, and Test / Sign in / ✕ Remove (two-click) per sub-bot. Step 4 shows verified state per sign-in; Finish lists sub-bots with status.
- **Step 5 first moves:** per verified sub-bot, the obvious basic first move — Suno gets an inline create-song form (exists in 🎵 Songs too), other presets get a topic/focus-filled Ask prompt (13-entry first-move registry in presets.rs). Document drafting remains below as the no-connection path.
- **Song style/language fix:** Suno simple mode takes `description` alone (a separate style param mixed in is a 400), so the GUI now folds style+language words into the description Suno receives (`simple_mode_description`); creation completion shows clip ids and auto-refreshes the song library.
- **Opening an existing bot opens it:** picking a bot in the wizard (or the top picker while in the wizard) lands on its Bot package/Today page, which now leads with a ready-to-run card — what it does, ▶ Run due routines now, Always-on state, Pause/Resume, Delete bot.
- Leaving Connections clears stale edit/pending-preset state ("Editing X…" no longer follows you across screens). 43 tests pass; clippy/fmt clean.

## 1.6.2 — Windows follow-up fixes (verified on a real Windows PC)
- **Cargo dual-bin warning gone**: the legacy `grok-connect-bot` binary is now its own shim file (`src/bin/grok-connect-bot.rs`) with `autobins = false` — building no longer warns that `src/main.rs` backs multiple targets. Both binary names (`mcprs`, `grok-connect-bot`) still produced.
- **KB resolution**: after `~/tools/knowledge`, falls back to `$GROK_CONNECT_HOME/knowledge` before the cwd-relative `knowledge` — fresh rigs (Windows temp/state homes) can seed a KB without env vars. The empty-KB message now names the fix (`GROK_KB_DIR` / seed the printed path).
- **Windows verification runbook**: `docs/WINDOWS.md` + `scripts/verify-windows.ps1` (file-based, immune to the SSH stdin heredoc output-drop quirk; documents WinLibs PATH, curl.exe-over-SSH, GUI session-0 vs scheduled-task launch, and the empty-MainWindowTitle-on-locked-desktop verification criterion).
- Verified on Windows 10 (x86_64, DESKTOP-RTLN2PH): suite incl. e2e, release build (no dual-target warning), `--check`, KB fallback via seeded state-home knowledge, calendar-feed smoke (200/404), GUI alive in Console session via scheduled task.

## 1.6.1 — Windows portability fixes (verified on a real Windows PC)
- `home()` and KB lookup now fall back to `USERPROFILE` on Windows (no `HOME` env there — state previously landed in `./.grok-connect-bot` relative to cwd).
- CSPRNG on Windows via `BCryptGenRandom` (PKCE verifiers/state and calendar tokens previously fell back to time-derived bytes without `/dev/urandom`).
- Verified on Windows 10 (x86_64): full test suite incl. e2e, release build, `--check`, daemon + calendar-feed smoke (200/404), and GUI launch in the interactive session. Windows CI job remains in the pipeline.


## 1.6.0 — raise-the-floor sprint (Windows CI, e2e tests, confidential OAuth, state backup)
- **Windows CI job** added alongside macOS + Linux (both previous jobs unaffected).
- **Confidential OAuth clients supported** (`client_secret_env`): Google Calendar's official MCP is now actually usable — create a Desktop-type Google OAuth client, set Client id + Client secret env on the connection, Sign in. Preset notes updated.
- **End-to-end CLI tests** (`tests/e2e.rs`): bot/cofi/routine/daemon-tick/task-export/state-roundtrip against the real binary in a temp home.
- **Cooperative job cancellation** for song creation phases; buttons across jobs now truly stop between phases where possible.
- Settings/wizard: ✨ qwen3:8b one-click pull recommendation.
- **State export/import** (`mcprs state export|import`, Settings buttons): bots/routines/tasks/settings/runs as a zip — OAuth tokens never included, calendar token stripped, imports back up replaced files first.
- `MCPRS_SCREEN=<screen>` env hook to open a specific panel (support/screenshots).


## 1.5.0 — Setup wizard + Calendar month view
- **🧙 Setup wizard**: six guided steps (Bot → Model → Connection → Sign-in → First task → Finish), auto-opens on first run with no bots; live completion state, in-app model pull, preset gallery, per-connection Test, sign-in, draft-your-first-task, and always-on finish. Overview checklist links into it.
- **📅 Calendar month view**: month grid of routine occurrences (engine-computed, RRULE-accurate) plus run history per day, click a day for its schedule/runs detail. Month navigation + Today.
- Calendar feed and .ics export carry over from 1.4.0/1.1.0; see docs/PRESETS_AND_CALENDAR.md and docs/JETSON.md (ARM64 test recipe).


## 1.4.0 — P2 polish sprint
- **OS notifications** when routines finish/fail (Settings toggle, macOS Notification Center / Linux notify-send).
- **❓ Help panel** with shortcuts (Cmd/Ctrl+1–9 sections, Cmd+, Settings — now actually implemented) and concept guides.
- **Theme/font settings**: dark/light/system + UI scale slider, applied live and persisted.
- **Calendar LAN feed**: opt-in daemon-served `.ics` subscription URL (tokenized path, Settings/Always-on aware) alongside the one-time export (`mcprs calendar feed on|off|url`).
- **Routine duplicate** (GUI + `routine clone`), bot export now bundles routines (import restores them as needs-review; legacy bare-bot exports still import).
- **Update check** in Settings against GitHub Releases (manual download, no silent installs).
- Empty-state guidance (Connections/Tools/Routines), Overview "Today" now lists only due-today routines, smaller minimum window (760×520).
- CI gains a Linux job (fmt/clippy/tests) so signal flows even when macOS runners are capacity-starved; CONTRIBUTING + issue templates added.


## 1.3.0 — P1 trust & polish sprint
- **Ask runs the exact approved plan** (GUI preview → Run executes those calls verbatim via `execute_approved_plan`, re-validated; no silent re-plan).
- **Validation instead of silent defaults:** routine-step JSON errors refuse the add with the parse error; generic tool forms validate required/integer/number/object fields before running.
- **Model pull in Settings** (streaming progress + cancel) and tool-capable badges in the catalog; precedence (settings.json > env) stated in Settings and `settings show`; warning when the configured model isn't installed.
- **Streaming jobs:** song creation reports phases, jobs have a Cancel-view button (honest detach), model pull streams progress.
- **Tools panel:** switching connections without cache clears stale tools; cache age shown.
- **Token-env daemon warning** on connection cards + Always-on panel (launchd env limitation).
- **Staged package edits:** topics now stage in the editor buffer with an "unsaved changes" indicator — Save applies everything at once.
- **Bot export/import** (`bot export|import`, GUI export button) and Open-state-folder button.
- Help text rebranded to MCPrs; clearer no-tools error. Routine editor shows an amber needs-review note (daemon skips until approved).


## 1.2.0 — Todo & Task bot (draft anything, send it anywhere)
- New **✅ Tasks** panel + `mcprs task add|list|do|show|export|delete`: create simple deliverables (email/report/info/doc/slides/sheet/note) from instructions, optionally researched from the web + local notes, drafted by your configured model into formatted markdown.
- Result pane is a copy-paste/share hub: **⬆ Share / send…** → copy markdown/HTML, save .md/.html/.docx/.pptx/.xlsx/.csv, print, email via your mail app (mailto:), open in default app — no platform OAuth involved.
- Document writers (`src/docs.rs`) ported from `~/agentic-browser-v2`'s OOXML writers: dependency-free .docx/.xlsx (typed cells, formulas, leading-zero-safe)/.pptx generation via a hand-rolled stored-ZIP writer. Roadmap revised in BLUEPRINT §13.


## 1.1.0 — popular presets + calendar export
- Preset registry (`src/presets.rs`): one-click add for Suno, Replit, GitHub, Notion, Figma, Meta Ads, TikTok (official hosted OAuth); LinkedIn, YouTube, X, Spotify, Instagram/Facebook Pages (community stdio, env names prefilled); Google Calendar official (advanced — own OAuth client). GUI gallery in Connections + Add-Site; CLI `connect presets` / `connect add-<id> <bot>`. Research + honesty notes in `docs/PRESETS_AND_CALENDAR.md`.
- Routine dry-runs now validate wiring: missing connection or tool-not-in-cache fails loudly (previously green on broken templates). Daily-post template corrected to the real `linkedin_post_create` tool.
- Built-in calendar: `.ics` export (`mcprs calendar export <bot>` / GUI Overview button) — routines as recurring events + recent runs, importable/subscribable on iOS/Android/Windows. LAN feed design documented.


## 1.0.0 — blueprint complete
- Native provider tool-calling (Ollama + OpenAI-compatible) with a bounded, validated agent loop and JSON-plan fallback for models without tool support.
- On-disk per-connection tool cache (`connect cache`, Doctor/GUI Test refreshes it; Ask reads cache first).
- Site builder gains model extraction from docs (auth/scopes draft, always labeled UNVERIFIED, human confirms in GUI; only overrides inconclusive probes).
- Legacy ratatui TUI removed after GUI parity (all flows covered; schema/library helpers salvaged into `tools.rs`); `mcprs tui` alias opens the GUI. ratatui/crossterm deps dropped.
- Packaging: `scripts/make_app.sh` now stamps the real version; signed/notarized build path exercised with Developer ID.


## 0.8.0 — MCPrs: the full blueprint sprint

Product renamed to **MCPrs**. The folder (`~/grok-connect-bot`), state
(`~/.grok-connect-bot`), legacy binary name, and CLI remain so the
LaunchAgent and existing commands keep working; a second `mcprs`
binary (same code) is now the primary name.

- **GUI (egui)**: run with no command. Bot packages are the center:
  every bot has a display name, icon, tagline, and identity color used
  across the sidebar, routine rows, and run records. Open a package,
  retune its system prompt, daily focus, and rotating topics, save —
  the daemon picks it up on its next tick. Panels: Bot package/Today,
  Ask (plan preview → run), Connections (test/sign-in/storage status),
  Tools (schema forms incl. enums), Songs, Routines (schedule editor,
  step builder, dry-run, approval), Runs, Add a site, Always-on,
  Settings (Ollama catalog / BYOK). Legacy ratatui screen: `mcprs tui`.
- **Routines v2**: steps are tool calls *or* LLM templates; outputs
  chain (`{{steps.draft.output}}`, `{{bot.topic}}`, `{{bot.daily_focus}}`,
  `{{inputs.x}}`, `{{run.date}}`). Schedules: interval, daily-at,
  weekly, cron — with next-run computation and misfire policy.
  Approval model: routines daemon-run only when their definition hash
  is approved; any edit flips them to needs-review. Failure backoff
  (never a 30 s hot loop), single-flight daemon lock, run records in
  `runs.jsonl` with per-step results.
- **Provider layer** (in `grok-shared`): Ollama model catalog +
  chat-model picking (never embedding models), OpenAI-compatible BYOK
  chat (key from env by name, never stored). Settings in
  `settings.json`; CLI: `models`, `settings show|set-model|set-provider`.
  `ask` validates planned calls against real tools before running.
- **Core hardening**: library crate + thin binary; atomic saves
  (temp+rename, 0700/0600), corrupt files moved aside instead of
  silently emptied; MCP stdio request timeouts + stderr logs +
  `tools/list` pagination; pooled held HTTP sessions for routine runs;
  `structuredContent`/`isError` surfaced; OAuth `--client-id` support,
  callback timeout, and visible Keychain-vs-file-fallback status in
  `doctor`. Tests pass in parallel (13 unit tests).
- **Packaging**: `scripts/make_app.sh` builds `dist/MCPrs.app`
  (ad-hoc by default; Developer ID + notarization via env, FileMap
  pattern). Daily-song and daily-post-draft routine templates in the GUI.

## 0.2.0
- In-app screen is the default: create songs, custom lyrics and style, ask, any-tool forms from server schemas, my songs, routines, always-on, sign-in, add a site.
- Tokens move to the Mac Keychain with a file fallback and earlier refresh.
- Suno login asks for Suno's own scopes; held HTTP sessions keep the MCP session id.
- Generic site builder learns new MCP sites from an MCP url (web or stdio command) plus a docs url.
- Shared code lives once in grok-shared.

## 0.1.0
- First MVP: bot registry, cofi tools in Rust, MCP stdio and HTTP clients, routines and daemon.
