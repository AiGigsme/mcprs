# MCPrs — First-time-user obstacle register (pre-public review)

Date: 2026-12-11 · Reviewed at commit `ee8542a` (v1.0.0) · Repo still **private**.
Method: clean-state walkthrough in a temp `GROK_CONNECT_HOME` (CLI) +
code audit of every first-run surface (GUI empty states, Settings,
Connections, OAuth, daemon install, packaging), plus the live app.
Status update 2026-12-11 (v1.2.0 public-launch sprint): **all P0 items addressed** — release asset published (signed/notarized zip), LICENSE + screenshot in README, connection edit/delete + bot delete (GUI+CLI), song Play/Open, site-builder won't save unreachable endpoints without explicit confirmation, first-run checklist card on Overview, platform honesty in README + cross-platform browser opener, LinkedIn preset/tool/dry-run fixes (P0-7), stdio env_names in presets + GUI form (P0-8). P1 sprint landed in v1.3.0 (approved-plan execution, JSON/form validation, model pull, job cancel+progress, precedence disclosure, stale-tools fix, token-daemon warnings, staged package edits, help rebrand, export/import, approval note). P2 sprint landed in v1.4.0 (notifications, Help+shortcuts, theme/font, routine clone, update check, empty states, Today filter, Linux CI, CONTRIBUTING/templates, calendar LAN feed). Remaining named partials: Setup wizard (checklist card stands in), fresh-machine test (temp homes only).

Severity: **P0** = a new user plausibly bails before ever succeeding ·
**P1** = friction/confusion that costs trust or support burden ·
**P2** = polish/missing niceties.

## Verdict: NO-GO for flipping public yet

The engine is real and proven with your own accounts, but a stranger's
first 15 minutes hit a wall of small traps: no downloadable build, no
screenshots, no license file, no guided setup, connections they can't
edit or delete, a headline LinkedIn example that references a
connection/tool that doesn't exist, and songs they can't actually play
from the app. None of these need new architecture — most are
half-day fixes — but together they read as "unfinished project" on day
one. Fix the P0 list (§6) first; it's roughly a day of work.

## 1. The first 15 minutes, as a stranger lives them

1. **GitHub landing page.** Bare README text, no screenshots, no
   release download, no license badge/file. To run it they must have
   Rust installed and build from source. *Bail point: most GUI-app
   visitors.*
2. **`mcprs --help`.** First line still says `grok-connect-bot`, and
   30+ commands scroll by. Nothing says "run with no args for the app."
   *Confusion, minor.*
3. **Launch the GUI (if they built it).** Welcome screen is a single
   "Bot id" form. No setup wizard, no checklist, no sample bot.
   After creating the bot, the status line says to add cofi — but
   *where* is undisclosed; they must hunt the sidebar. *Bail point.*
4. **Model.** Settings → host prefilled `localhost:11434`. If Ollama
   isn't installed/running: error text is actually good ("Is it
   running? `ollama serve`") — but there is no install link/button
   and **no way to pull a model inside the app** (Forge has this;
   MCPrs only lists installed ones). A user with zero models must
   leave to a terminal: `ollama pull …`, and they must guess which
   model is "good for tools" (catalog shows sizes, no guidance
   badges). *Bail point.*
5. **`OLLAMA_HOST` surprise.** Once `settings.json` exists (any Save
   in Settings), the env var is silently overridden by the file.
   Verified live: with settings saved, `OLLAMA_HOST=http://127.0.0.1:9`
   was ignored and the app happily used localhost. Nothing documents
   the precedence. *Confusion/support burden.*
6. **Add Suno.** Connections panel has no preset buttons — a typed
   MCP URL is required (presets hide in the Add-Site panel). A typo'd
   URL can never be edited or deleted from the GUI afterwards (see
   P0-3). Browser sign-in works on macOS, but the login URL is only
   ever printed to the (invisible) GUI process stdout; if the browser
   doesn't open (Linux/Windows: `open` command doesn't exist), there
   is no copyable URL and no cancel — the spinner sits for up to
   5 minutes. *Bail point off-macOS; friction on macOS.*
7. **Ask.** Preview shows a plan; **Run plan re-plans from scratch**
   instead of executing the approved plan — the model may choose
   different calls than the ones just approved. No streaming, no
   cancel; a slow local model (300 s timeout) looks frozen.
   *Trust hit.*
8. **Songs.** Create works, but the library row offers Show (a raw
   JSON dump), Publish, Private — **no Play / Open-in-Suno link**.
   The one delight the app exists for isn't listenable inside it.
   *Bail point for the Suno-led audience.*
9. **Routines / "daily LinkedIn post".** The GUI template creates a
   routine wired to a `linkedin` connection and `create_post` tool
   that do not exist yet and are never explained. Dry-run *succeeds*
   (it doesn't validate connections/tools), so the template looks
   fine until the first live run dies with `bot demo has no
   connection linkedin` (verified). Adding steps still means
   hand-writing JSON in a text box — invalid JSON is **silently
   replaced with `{}`**. *Bail point for the headline use case.*
10. **Always-on.** Works on macOS; on Linux/Windows the Install
    button writes a LaunchAgent plist under `~/Library` and fails
    with raw launchctl errors. Token-env connections silently lose
    their env vars under launchd (plist sets only PATH +
    GROK_CONNECT_HOME), so token-based routines fail in the daemon
    while looking healthy in the GUI. No completion/failure
    notification ever arrives; failures live in a log file. *Bail
    point off-macOS; silent-failure trap on macOS.*

## 2. P0 — fix before public

| # | Obstacle | Evidence | Fix (effort) |
|---|---|---|---|
| P0-1 | No downloadable build. `dist/` is gitignored; no GitHub Release exists. Strangers must `cargo build` (Rust toolchain required). | `gh release list` empty; `.gitignore: /dist` | Publish a GitHub Release with the signed/notarized zip (+ SHA256SUMS) — the artifact already exists locally. Link it at the top of README. (1 h) |
| P0-2 | No LICENSE file (Cargo.toml says MIT, but no LICENSE in repo → legally all-rights-reserved; GitHub shows no license). No screenshots/GIF anywhere in README (grep: 0). | `ls LICENSE*` → none | Add MIT LICENSE. Capture 3–4 GUI screenshots (Overview, Songs, Routines, Add-site) into README. (~1 h) |
| P0-3 | Connections can't be edited or deleted — GUI has Test/Sign-in/Enable only; CLI `add-*` overwrites by name but there is no remove. A typo'd URL or garbage saved connection (see P0-5) is permanent clutter. Bots likewise can't be deleted or renamed (no CLI verbs either). | `src/gui.rs` Connections panel; no `bot delete`/`connect remove` in usage | Add Delete (with confirm) + a minimal Edit form (URL/command/auth/client-id/token-env) in GUI; `connect remove` + `bot delete` CLI verbs. (M, ~half day) |
| P0-4 | Songs can't be played/opened from the app. Rows show title/status/id; Show dumps raw JSON; `audioUrl`-style fields are never surfaced as Play/Open actions (blueprint §6.5 promised this). | `src/gui.rs` Songs rows; no `audioUrl` handling in `src/` | Parse `audioUrl`/stream/image URLs from `audio-retrieve` responses; add ▶ Play (system player/`open`) and Open-in-Suno buttons. (S–M) |
| P0-5 | Add-Site saves connections even when the MCP URL is completely unreachable, guessing `oauth`. Verified: `connect build demo local http://127.0.0.1:9/mcp …` → "Saved", login type oauth, next step inevitably fails. Combined with P0-3, junk accumulates forever. | `src/sites.rs::analyze_site` fallback arms | Don't save on unreachable probe without an explicit "save anyway" click; label guessed auth in the connection card ("unverified"). Keep the confirm step meaningful. (S) |
| P0-6 | No first-run guidance. No Setup wizard (blueprint §6.1 was never built), no "finish these 3 steps" checklist, no sample bot. After bot creation the next moves are undiscoverable; Settings doesn't explain Ollama install/pull or model-data precedence (P1-3). | `src/gui.rs` has no Setup screen; Overview empty state is one form | Minimal viable: a dismissible checklist card on Overview (1 ✓ bot, 2 model reachable, 3 ≥1 connection tested, 4 sign-in) computing state from existing data; deep-links to panels. Full wizard optional. (M) |
| P0-7 | LinkedIn headline example is a dead end: template + README reference `linkedin.create_post` with no named real MCP server to connect, no concrete command/URL example, and dry-run doesn't validate that the connection/tool exists. | GUI template in `src/gui.rs::show_routines`; README §Routines; dry-run verified green on missing connection | Name a concrete server in docs/template (hosted MCP URL or exact `npx …` command the maintainer has verified); make dry-run validate connection + tool existence against cache/live list and warn loudly. (S–M) |
| P0-8 | stdio servers needing API keys are unusable from the GUI: `Conn.env_names` exists and is honored at spawn, but neither GUI nor CLI exposes a way to set it (only hand-editing bots.json). Most community MCP servers need exactly this. | `env_names` appears only in `src/lib.rs` definition/spawn | Add env-name fields to GUI add/edit connection + `connect add-stdio --env NAME` (repeatable). (S) |
| P0-9 | Platform story is macOS-only in practice but nowhere stated: OAuth login shells out to `open` (absent on Linux/Windows → GUI login impossible, URL invisible), Always-on writes LaunchAgents anywhere, CI runs macOS only. README/Cargo imply general Rust support. | `src/oauth.rs` browser open; `plist_path` unconditional; CI `runs-on: macos-latest` | State "macOS first; Linux/Windows builds compile but login/daemon are macOS-only today" in README, **or** fix `open` → platform opener (`xdg-open`/`start`) + guard daemon install with a clear message. Do the opener fix regardless. (S) |

## 3. P1 — friction that erodes trust (fix soon after launch)

| # | Obstacle | Evidence | Fix |
|---|---|---|---|
| P1-1 | **Ask executes a different plan than approved.** Preview and Run are separate `ask_bot` invocations; the model re-plans. GUI copy ("review it, then Run plan") implies identity. | `src/gui.rs::show_ask` Run button calls `ask_bot(…, true)` fresh | Execute the exact previewed calls: cache the preview plan (steps+args) in app state and run those; re-plan only if the user edits the task. |
| P1-2 | **Invalid JSON in routine step args silently becomes `{}`.** No error, wrong tool call fires later. | `serde_json::from_str(...).unwrap_or_else(json!({}))` in Add-tool-step | Parse error → surface in status bar + refuse save. Also validate required-field presence against cached schema when available. |
| P1-3 | **Settings vs env precedence undocumented + silent.** Once settings.json exists it overrides `OLLAMA_HOST`/`GROK_ASK_MODEL`; a bogus configured model falls back to an installed one with only a subtle "(effective: …)" note. | `provider_config()` in `src/lib.rs`; verified live | Print precedence in Settings ("file wins over env") and warn when configured model isn't installed ("using X instead"). |
| P1-4 | **No model pull / install help in-app.** Settings lists installed models only; zero-model users must exit to a terminal and guess a model name. No "good for tool-calling" guidance in catalog. | `src/gui.rs::show_settings` | Add `ollama pull` action with progress (Forge's SetupHandle pattern) or at minimum a copyable command + recommended-model badges (qwen3/llama3.1-class = tool-capable). |
| P1-5 | **Tools panel stale-state bug:** switching connections loads cache if present, but if absent the *previous* connection's tool list stays displayed under the new selection. Cache age isn't shown in Tools either. | `src/gui.rs::show_tools` conn-change block | Clear list on switch when no cache; show "cached HH:MM · Refresh" affordance. |
| P1-6 | **Generic tool form silent coercions:** invalid integers become strings, invalid objects become `{}`, arrays are comma-split — errors surface only as a server failure later. | `src/tools.rs::parse_typed_value` fallbacks | Field-level validation messages before Run enables. |
| P1-7 | **No job cancel / no progress.** Long jobs (song create, LLM calls) show only a spinner label; abandoning via a new job discards the result but the old thread keeps side-effecting (e.g. publish). | `src/gui.rs::spawn` generation scheme; no Cancel button | Cancel button that at least detaches honestly ("job detached; it may still finish") + progress text where servers provide status (song wait states). |
| P1-8 | **Token-env connections vs daemon:** launchd environment lacks the user's shell env, so token routines fail unattended while Doctor (run in the GUI shell) looks fine. Undocumented. | `plist_text` env dict; README silent | Warn on token-auth connections in Always-on panel; document the limitation; long-term: Keychain-backed token storage for token conns too. |
| P1-9 | **Inconsistent save model in Bot Package:** topics add/remove and pause write instantly; name/color/focus need Save — with no dirty indicator. Navigating away and back keeps buffers, so "did that save?" is unanswerable. | `src/gui.rs::show_overview` | Single rule: everything saves via Save (with ● unsaved badge), or everything is instant. Pick Save-everything. |
| P1-10 | **CLI `--help` branding/emptiness:** still titled `grok-connect-bot`, lists 30+ commands, never mentions the GUI default. `ask` with zero tools errors `Failed: .` (empty list). | `usage()` in `src/lib.rs`; verified live | Retitle MCPrs, lead with GUI + the 6 common commands, push the rest below the fold; fix empty-failed formatting. |
| P1-11 | **State discoverability:** data hides in `~/.grok-connect-bot`; Settings shows the path as plain text (no Open Folder), no export/import of a bot package or routine, no backup reminder. | `src/gui.rs::show_settings` | "Open state folder" button; Export/Import bot (JSON) maybe post-launch. |
| P1-12 | **Routine approval opacity:** every edit flips to needs-review; the daemon then skips silently (one log line). A new user who edits a schedule and walks away sees "enabled, daily 09:00" and nothing ever runs. GUI badge exists but consequences aren't explained where the edit happened. | `engine::daemon_can_run`; editor Save buttons | On any edit that flips approval, inline note: "Needs review — daemon will skip until you Approve." (one line in editor + status). |

## 4. P2 — polish and missing niceties

- **No notifications** when routines finish/fail while the app is closed (macOS Notification Center would fit the daemon model).
- **No Help/shortcuts surface** in-app (README is external only); no keyboard shortcuts beyond egui defaults.
- **No theme/font/accessibility settings** (Forge has them; MCPrs Settings is provider-only); status dots are color-first (text labels mostly save this).
- **Window minimum 900×600** — hostile on small/VM displays.
- **No bot/routine export, clone, or share**; routines can't be duplicated in GUI.
- **No auto-update check** against Releases (acceptable if Releases exist per P0-1; link "Check for updates" to the release page at minimum).
- **Empty-state copy** is thin everywhere (Runs: "No runs recorded yet" is the high-water mark; Connections/Tools/Routines cold states don't teach the next click).
- **Overview "Today" panel lists all routines**, not just today's — relabel or filter.
- **CI is macOS-only** while Cargo carries a Linux eframe target — either add a Linux job or stop implying support (ties to P0-9).
- **Dual-binary manifest warning** (`main.rs` in two targets) is harmless but visible in every build log a contributor sees.
- **No CONTRIBUTING/issues templates** — minor for a personal-tool public debut.

## 5. Missing-feature checklist (market expectations)

Setup wizard · model pull in-app · song playback/open-link ·
connection edit/delete · bot delete/rename · stdio env UI ·
job cancel + progress · run notifications · export/import ·
theme/font settings · release artifacts + screenshots + LICENSE ·
Linux/Windows login opener + daemon guards · dry-run validation of
connection/tool existence · Settings/env precedence disclosure.

## 6. Minimum gate before flipping public (suggested order)

1. **P0-1 + P0-2** (release asset from the existing notarized zip,
   LICENSE, screenshots) — ~1 hour, highest first-impression value.
2. **P0-3 + P0-8 + P0-5** (connection delete/edit, stdio env field,
   don't-save-unreachable) — prevents the permanent-junk state.
3. **P0-4** (Play/Open for songs) — the demo moment.
4. **P0-7** (concrete LinkedIn server example + dry-run validation).
5. **P0-6** (checklist card) + **P1-1** (execute approved plan) +
   **P1-2** (JSON errors surfaced) — trust fixes.
6. **P0-9** (platform honesty paragraph + opener fix).
7. Re-walk this list with a truly fresh temp home + GUI clicks;
   then flip visibility.
