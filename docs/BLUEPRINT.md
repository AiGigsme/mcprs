# Grok Connect Bot — Review & Blueprint to a Real App (Forge-grade)

Date: 2026-12-11. Status: proposal, no code changed by this document.
Scope reviewed: `~/grok-connect-bot` (v0.2.0, 3,842 lines), `~/grok-shared`,
`~/grok-cursor-bot`, live state in `~/.grok-connect-bot/` (bot `demo`:
cofi + suno, routine `daily-song`, LaunchAgent daemon running),
and Forge at `~/Documents/Default Project` as the polish reference.

## Verdict up front

**Keep it all-Rust. Keep the folder, binary name, CLI, and state folder.
Change the internal format and the primary UI.**

- "Format" meaning *distribution* (one Rust binary, `~/.grok-connect-bot`
  state, `daemon install` LaunchAgent) is good — do not move folders,
  do not rewrite in Python/TypeScript/Electron, do not merge in the
  cursor/coding bot. Every past deviation note already learned this:
  moving paths breaks the user's LaunchAgent and muscle memory.
- "Format" meaning *code/UI shape* (binary-only crate, UI importing CLI
  internals, menu-only ratatui TUI) is why it feels rough. Forge's shape
  is the proven fix on this machine: `lib` + thin `bin`, one module per
  concern, generation-scoped background tasks, approval gates that pause
  the agent, a Setup wizard, Settings UI, persisted session, and
  `scripts/make_app.sh` producing a signed `.app`.

So: **Forge's architecture and polish, Connect's domain.** ratatui stays
only as a frozen legacy `tui` subcommand during transition; the primary
screen becomes an egui GUI (same `eframe`/`egui 0.38` stack as Forge,
which already builds, signs, and runs here).

---

## 1. What the review found (evidence, not opinion)

### What genuinely works — keep and harden, don't rewrite

| Piece | Evidence |
|---|---|
| MCP over stdio, held alive | `mcp.rs:14-99` spawn + `initialize`/`initialized`, `ping`, `alive` in `serve`; Drop kills child |
| MCP over HTTP (Streamable) | `mcp.rs:266-326` held `HttpConn`: session-id kept, `notifications/initialized`, protocol `2025-03-26`, 401 `WWW-Authenticate` surfaced in errors |
| OAuth 2.1 login | `oauth.rs`: discovery via protected-resource metadata → auth-server metadata, dynamic client registration, PKCE, state-checked local callback, refresh 180 s early, token never printed, safe `token_info` (type/scope/aud/expiry) |
| Suno song flow | `song.rs:81-196` create (simple + custom lyrics/style/title), `audio-wait`, publish via `audio-settings`, show/edit; idempotency key regenerated per run (`grok_connect_bot.rs:159-172`) |
| Ask (LLM plans tools) | `grok_connect_bot.rs:300-362`: gather tools → model returns `{"calls":[...]}` → preview without `--yes` → execute → summarize; aborts if a named service gave no tools (no invented results) |
| Generic site builder | `sites.rs:45-135`: MCP-url + docs-url → keyword hints + unauthenticated probe → auth guess (none/oauth/token) → saved conn + note in `sites/` |
| Routines + daemon | `grok_connect_bot.rs:364-520`: tick loop (30 s), held stdio conns, LaunchAgent plist with `RunAtLoad`/`KeepAlive`, install seeds schedule so install never spends a song. Live: `com.grokconnectbot.demo` PID running |
| cofi built-ins | `grok-shared/src/lib.rs`: `web_search`, `read_page`, `kb_search/list`, `ask_llm` in pure Rust, shared with cursor-bot |
| Generic tool form logic | `tui.rs:47-165` `schema_props`/`parse_typed_value`/`parse_library` — real, tested logic buried in the TUI file |

Tests today: `cargo test -- --test-threads=1` → **8 passed**.
`cargo test` (parallel) → **2 fail**: tests race on the process-global
`GROK_CONNECT_HOME` env var (`grok_connect_bot.rs:1131+`). The CI script
`~/ci-grok-apps.sh` hides this with `--test-threads=1`. That's a design
smell to fix in 0.3, not a test to delete.

### Why it feels "super rough" — the load-bearing gaps vs. the objective

Objective restated: *standalone Grokbot/MCP simulator for everyday
routines — user supplies MCP URL + docs URL (or stdio command), tools are
discovered, durable task runners execute on schedule (e.g. post to
LinkedIn daily on chosen topics, create Suno songs in a style), driven by
a selectable local Ollama model or an API model.*

1. **Routines cannot do the headline jobs.** A routine is a fixed list of
   tool calls with *static* JSON arguments (`Routine`/`Step`,
   `grok_connect_bot.rs:36-51`). There is no LLM step, no template
   variables, no passing one step's output into the next step. "Draft a
   LinkedIn post about today's topic, then post it" is impossible today:
   the text a model writes cannot flow into the next tool call. This is
   the single biggest gap — everything else is polish.
2. **The scheduler is not durable or calendrical.** Only `every_mins`
   intervals since the last *successful* run. Times are raw epoch seconds
   (`"last run epoch 1796917113"`). No daily-at-9am, no weekdays, no
   timezone, no cron. On failure `last` is never updated
   (`grok_connect_bot.rs:404`), so a failing routine retries **every
   30 s tick forever** — for Suno that burns credits; for posting, spam.
   No overlap lock, no run id, no per-step timeout, misfire-while-asleep
   behaviour is accidental.
3. **No model selection in this app.** `ask` hardcodes
   `llama3:latest` via `GROK_ASK_MODEL` only (`:327`). No `/api/tags`
   catalog, no picker, no hosted/OpenAI-compatible provider. The
   cursor-bot already has model picking (`pick_model`,
   `list_ollama_models`) and Forge has the full pattern (catalog +
   Setup pull + BYOK). Connect-bot uses neither — the code lives in the
   wrong sibling.
4. **The TUI blocks and dumps raw text.** Many screens call MCP
   synchronously on the UI thread (`open_songs`, `open_connections`
   lists every connection's tools, routine run, add-site probe) — the
   screen freezes. Only ask/song-create use the `Working` spinner, with
   a bare `mpsc<String>`: no progress events, Esc drops the receiver but
   the job (and a possible publish) continues unseen. Result screens are
   raw JSON text. Songs show id/status strings — no play/open link, no
   artwork. The lyrics input box is 5 rows high with the cursor clamped
   to row 2 (`tui.rs:927`). There is no bot switcher (bot fixed at launch
   to the first bot), no model picker, no Settings screen. Generic-form
   support is top-level-only: `enum` values, nested objects/arrays,
   defaults, and field validation are all missing.
5. **Persistence is fragile.** `load()` swallows corrupt JSON into
   "empty" (`:62-68`); `save()` truncates in place, non-atomically, no
   lock, no schema version, no backup. One torn write loses all bots.
6. **MCP client is thin.** Stdio: no request timeout (a hung server hangs
   the app/daemon forever), child `stderr` is `Stdio::null()` (errors
   invisible), no respawn, no `tools/list` pagination, notifications
   silently skipped. HTTP: **every call re-initializes a fresh session**
   (`http_call_tool` → `connect`, `mcp.rs:185-193`) — the held
   `HttpConn` is thrown away per call, and routines only "hold"
   connections for stdio. `structuredContent` and `isError` are dropped
   by `result_to_text`.
7. **OAuth is solid but has two traps.** (a) Keychain failure is silent:
   if any token doesn't reach the Keychain, *all* tokens are written to
   the `0600` file fallback (`oauth.rs:172-176`) — and that is the
   current live state on this machine (tokens present in
   `~/.grok-connect-bot/oauth.json`, no `oauth_index.json`, Keychain
   entry absent). The UI never warns. (b) The "no dynamic registration"
   error promises `--client-id` (`oauth.rs:347`) which does not exist.
   Plus the Suno-specific scope fallback `api:v0 offline_access`
   (`:268`) leaks into every generic site.
8. **Site builder is a guesser, write-only.** Keyword line-grep (max 12
   lines), heuristic auth, stdio commands split on `split_whitespace`
   (quoted args break), no env-var support for stdio servers that need
   keys, and the learned `sites/*.md` note is never read back by the app.

### Forge comparison (what "similar to Forge" concretely means)

| Forge (0.27.0, proven here) | Connect today | Blueprint target |
|---|---|---|
| egui `.app`, mouse, panels | ratatui menus, keyboard-only | egui `.app` + CLI/daemon headless |
| `lib` + thin `bin`, module per concern | binary-only, `grok_connect_bot.rs` is 1,326 lines of CLI+core+tests | lib core + `main.rs` dispatch |
| AgentTask states; model *proposes*, human approves; generation-scoped events | 2-shot JSON plan; `--yes` flag or nothing | Run state machine: Planned → AwaitingApproval → Running → Done/Failed, generation-tagged |
| Ollama `/api/tags` catalog, size labels, Setup wizard with pull progress, BYOK provider | hardcoded model env var | Settings + Setup reuse patterns; catalog code moves to `grok-shared` |
| Session/settings persisted, versioned, atomic-ish writes | JSON files, corrupt→empty | same files, atomic temp+rename, `version` field, backups |
| Trust gate; constrained commands; approval separate from edits | any routine/tool runs unattended once saved | per-routine approval policy (exact-template hash); edit ⇒ re-review |
| `scripts/make_app.sh`, signed/notarized DMG, 129 tests | none; 8 tests, parallel-mode races | `make_app.sh` adapted; ≥1 ignored live-integration style test set |

---

## 2. Target product

**Grok Connect** — a local-first automation workbench for MCP services.

```
Bot (profile: prompt + connections + default model)
 └─ Connections (cofi built-in · HTTP MCP · stdio MCP)   ← login held, tools cached
     └─ Tools (discovered schemas, Doctor: fresh/error/latency)
         └─ Routines (durable scheduled step lists; steps can call tools
         │            and ask the model, outputs feed later steps)
             └─ Runs (history, per-step results, retry, artifacts)
```

Three ways in, one core: **GUI** (daily use), **CLI** (scripts/setup,
exactly today's commands), **daemon** (LaunchAgent, unattended runs).
All Rust, one binary inside the `.app`, state in `~/.grok-connect-bot/`.

Non-goals (say no explicitly): no shell/code-execution steps in routines
(v1), no multi-cursor-style editor ambitions, no merging cursor-bot in,
no cloud account/sync, no moving folders or renaming the binary path
until the `.app` ships (then the plist migrates deliberately).

---

## 3. Architecture (all Rust, Forge-shaped)

### Workspace layout — same folders, new insides

```
~/grok-shared/                 crate name unchanged (cursor-bot links it)
  src/lib.rs                   cofi tools (keep)
  src/provider.rs  NEW         Ollama catalog/chat/stream + OpenAI-compatible
                               chat; pick-chat-model logic moved from cursor-bot
~/grok-connect-bot/
  Cargo.toml                   [lib] grok_connect_bot + [[bin]] same name;
                               + eframe/egui 0.38 (Forge versions), chrono
  src/lib.rs       NEW         pub modules below (today: private mods in main file)
  src/main.rs      NEW (~80 ln) dispatch: no args → GUI; cli… → cli; daemon…
  src/cli.rs       NEW         today's run_cli/usage, unchanged UX
  src/store.rs     NEW         Store{dir}: atomic save (temp+rename), 0700/0600,
                               versioned JSON + .bak, injected everywhere
                               (kills the env-var test races)
  src/model.rs     NEW         Bot, Conn, Routine, Run types (serde, v2 schemas §4)
  src/mcp/{mod,stdio,http}.rs  hardened clients (§5), pooled HttpConn
  src/oauth.rs               kept + fixes (§5)
  src/sites.rs               kept probe → structured SitePlan (§6 wizard)
  src/song.rs                kept; gains audioUrl/status parsing for the panel
  src/agent.rs     NEW         planner loop (bounded, validated, §5)
  src/routine.rs   NEW         template render + step executor + scheduler (§4)
  src/daemon.rs    NEW         tick, lock, backoff, next-run (§7)
  src/gui/app.rs   NEW         egui app (Forge-style): sidebar + panels (§6)
  src/gui/{chat,connections,tools,routines,runs,songs,settings,setup,add_site}.rs
  src/tui.rs                 FROZEN legacy; salvage schema_props/parse_* into
                               tools.rs/song.rs with their tests; `app tui` only
```

Why egui and not "polish the TUI": the rough edges are inherent to a
terminal menu — dropdowns (model picker), multi-field forms with
validation, multiline lyrics editing, clickable song rows/links,
draft-review for posts, next-run clocks. Forge already proves egui
0.38 + this exact macOS signing path here. ratatui's remaining value
(headless/SSH) is covered by the CLI.

Why ureq stays (for now): the MCP/OAuth code works and is synchronous;
Forge needed tokio because LSP/agent streaming demanded it. Keep
sync + std threads returning **typed, generation-tagged events**
(Forge's `AgentTask` lesson) over channels. Revisit reqwest only if
SSE-stream GET / streaming chat in the daemon becomes necessary.

### Shared-code move (one line that pays twice)

`grok-cursor-bot` already implements: `/api/tags` listing, `pick_model`
(never embedding models), streaming Ollama chat, Grok HTTPS chat,
settings file. Move the *provider* half into `grok-shared::provider`
(Ollama + OpenAI-compatible, env-only keys, model catalog types like
Forge's `LocalModel`), cursor-bot and connect-bot both call it. This is
the Forge 0.13/0.24 pattern, minus egui coupling.

---

## 4. Data model v2 (migration-safe)

All files keep today's names; each gains `"version": 2`. Loader: missing
version ⇒ v1 migrate in memory; before first v2 write, copy originals to
`*.v1.bak`. `save` = write `file.tmp` → fsync → rename; dir `0700`,
secret-adjacent files `0600`. Corrupt file ⇒ rename to `*.corrupt-<ts>`,
start empty, **surface a banner** (never silent-empty again).

**settings.json** (new): provider kind (`ollama` | `openai_compat`),
host/base_url, model name, API-key **env var name** (never the key),
default bot, theme. Per-bot model override optional later.

**bots.json** — `Bot { name, prompt, connections }`, `Conn` gains:
`docs_url`, `env: {NAME: env-var-name}` (stdio secrets by reference),
`enabled`, `tool_cache: { fetched_at, tools[] }` (instant UI, offline
planning, Doctor staleness), `last_test: { at, ok, error, tool_count }`.

**routines.json v2** — the core upgrade:

```json
{ "name": "daily-linkedin-post", "bot": "demo", "enabled": true,
  "schedule": { "kind": "daily", "at": "09:00", "tz": "local",
                "misfire": "run_once" },
  "inputs": { "topics": ["local AI tools", "Rust automation"] },
  "steps": [
    { "id": "draft", "kind": "llm",
      "prompt": "Write a short LinkedIn post about {{inputs.topic_rotated}}…",
      "output_as": "post_text" },
    { "id": "publish", "kind": "tool", "connection": "linkedin",
      "tool": "create_post",
      "arguments": { "text": "{{steps.draft.output}}" } }
  ],
  "on_failure": { "retries": 2, "backoff_mins": [1, 5, 15] },
  "approval": { "state": "approved", "template_hash": "…" },
  "timeout_secs": 600 }
```

Template surface (deliberately tiny, no code execution):
`{{inputs.x}}`, `{{steps.<id>.output}}`, `{{steps.<id>.output.json.<path>}}`,
`{{run.date}}`, `{{run.index}}`, topic rotation = `topics[day_of_year % len]`
(stored cursor per routine, so "specific topics" rotate without repeats).
Schedule kinds: `interval_mins` (today), `daily_at`, `weekly_at`
(days+time), `cron` (5-field, v0.5 may hand-roll daily/weekly first and
add cron via a small parser — decide at implementation, test the math).

**runs.jsonl** — append-only, one line per *run* (not step):
`{run_id, routine, bot, started_at, finished_at, status, step_results[]
(truncated + artifact file refs in runs/<run_id>/), error, model}`.
ISO-8601 strings everywhere (chrono); epoch display dies.

Approval semantics (Forge invariant, adapted): the GUI/CLI always shows
the exact rendered plan before a manual run. A routine carries
`template_hash` of its steps+argument templates; daemon runs unattended
**only** while `approval.state == approved` and the hash matches. Any
edit flips it to `needs_review` — one click re-approves ("run this every
day" is the approval, recorded). New routines default to draft/dry-run:
first run renders outputs without calling mutating tools, user approves
the real thing. This is what makes unattended posting/song-spending safe.

---

## 5. Engine upgrades

**Agent loop** (replaces 2-shot `ask_bot`): bounded loop like Forge's —
system prompt = bot prompt + tool list (from cache); model replies with
either text or validated tool calls (native `tools` field for Ollama/
OpenAI-compat where supported, JSON-shape fallback kept); unknown tool /
schema-invalid args ⇒ error back to model, never silently executed
(today's `execute_plan` trusts the model blindly); each call passes the
approval policy; results feed back; `max_steps` (default 8); cancel via
generation token; streamer events → GUI chat. `ask_bot`'s good guard
(named service with no tools ⇒ stop, don't invent) is preserved.

**Routine executor**: renders templates step-by-step, `llm` steps call
`provider.chat` with the routine's model override or settings default,
`tool` steps call the pooled MCP client, fresh `idempotency_key` per run
(existing Suno lesson kept), per-step timeout, output captured to run
record. Deterministic and testable with a mock provider + fake MCP.

**MCP hardening**: stdio — stderr to `logs/<conn>.log` ring, request
timeout thread (30 s default, configurable), one respawn with backoff,
`tools/list` pagination cursor loop, env map applied at spawn. HTTP —
one pooled `HttpConn` per (bot, conn) owned by the session/daemon
(initialize once, reuse session-id), token supplied via callback into
the OAuth store (401 ⇒ force-refresh + retry once, as today),
`structuredContent` preferred, `isError` surfaced as failure.

**OAuth fixes**: Doctor/keychain status is *visible* ("Keychain ✓" /
"⚠ file fallback 0600 — fix: …"); implement the promised `--client-id`;
scope fallback becomes preset-specific (Suno preset only); callback
timeout 5 min with copyable URL in GUI; non-DCR servers get a
client-id field in the Add-Site wizard instead of a dead-end error.

**Site builder → wizard** (§6): LLM extraction over fetched docs
(auth kind, scopes, endpoints, example tools) rendered as an editable,
line-cited draft — the model *proposes*, the user confirms (Forge rule).
Structured `sites/<bot>-<conn>.json` replaces write-only `.md`; Doctor
reads it back. Stdio parsing uses proper argv tokenizing (quotes kept),
env-name fields included.

---

## 6. GUI blueprint (the "real app" part)

Forge-shaped shell: top bar (bot switcher ▾ · model switcher ▾ with
`/api/tags` catalog + refresh · daemon pill ●/○ · ⚙), left sidebar nav,
single content panel, status bar with next-run + last-error. Panels:

1. **Setup (first-run wizard)** — auto-opens like Forge's: check Ollama
   (host test + model catalog, pull button with progress), pick model,
   create bot, add first connection (presets: cofi, Suno, Replit …
   or Add-Site), test tools, done. Skippable, reopenable from Settings.
2. **Chat/Ask** — conversation; before executing, a **plan card** lists
   each call (connection.tool, pretty args) with *Run once* /
   *Save as routine* / *Cancel*; streamed answer; tool results as
   collapsible cards (raw JSON inside, never the default view); clear
   error state when a named connection has no tools.
3. **Connections** — card per conn: kind, URL/command, auth, token info
   (safe), tool count + cache age, last test result; buttons Test
   (async, spinner per card), Sign in / Re-sign-in, Disable. Add
   Connection form (preset / HTTP URL+auth / stdio command+env names).
4. **Tools** — search across connections; schema viewer; **form v2**:
   string/number/bool/enum-dropdown/array/object(JSON editor),
   required marks, schema defaults, inline validation errors, `@file`
   picker for long values; side-by-side preview; Run (approval rules
   apply). This replaces `tui.rs`'s one-field-at-a-time prompts.
5. **Songs** (visible only with a suno conn) — Simple/Custom tabs,
   lyrics editor (scrolling, monospaced), style field, publish toggle;
   progress = status events (queued→streaming→complete) instead of a
   spinner; library list with title/status/date and actions
   Play/Open link, Publish/Private, Edit, Refresh; raw replies under
   "Details".
6. **Routines** — table: name, schedule (human: "daily 09:00",
   "every 2 h"), next run, last run + status, enabled toggle, approval
   badge. Editor: step list builder (Tool step via Tools picker+form,
   LLM step with prompt + template preview + *test-render*), inputs/topics
   editor, schedule picker, dry-run button. Templates gallery: *Daily
   song* (migrates today's `daily-song`), *Daily post (draft)*,
   *Morning knowledge digest*.
7. **Runs** — history (filter by routine), step-by-step expansion,
   outputs/artifacts, Retry (new run), error with the Fix hint.
8. **Always-on** — LaunchAgent status card: installed?, PID, next runs,
   log tail; Install/Uninstall with confirm; honest copy: "while the
   Mac sleeps, nothing runs; missed runs follow the routine's misfire
   policy after wake."
9. **Add a new site (wizard)** — name → transport (HTTP URL or stdio
   command) → docs URL (optional; fetch + cited extraction, editable)
   → probe result → Save → Sign in (browser) → Test tools → Enable.
   The user's two-URL flow, but confirmed-by-human and verified, not
   guessed-and-saved.
10. **Settings** — Provider tabs: Ollama (host, catalog dropdown with
    sizes, serving status/unreachable reason, Pull model) ;
    OpenAI-compatible/BYOK (base URL, model, key env-name — key itself
    never stored/typed into settings file); per-app: default bot,
    daemon tick, theme/font (Forge 0.22 pattern, P2).

Every long action is async with typed events + cancel (Forge's
generation lesson): no screen ever blocks on MCP again. Errors are
sentences with a next action, not JSON dumps.

Example flows (acceptance stories):
- *Daily LinkedIn:* Add-Site with the user's MCP URL (hosted or
  `npx …` stdio) + docs URL → sign in → Tools shows post tool →
  Routines → template "Daily post (draft)": LLM step with topic
  rotation → tool step → dry-run shows rendered draft → Approve →
  daily 09:00. Runs panel shows each draft/post with full text.
- *Daily Suno song:* existing `daily-song` migrates; schedule becomes
  daily-at; Songs panel shows the new track after the run, Play works.

---

## 7. Daemon v2 (durable runner)

Same binary + LaunchAgent shape (`daemon <bot>`, KeepAlive, log file) —
the GUI's Install button manages that plist; when the `.app` ships, the
plist's program path migrates to the bundled binary (one deliberate,
tested migration, old path kept working meanwhile).

Changes: persisted `next_run_at` per routine (recomputed on load, stored
in `daemon_state.json` v2); single-flight lock file per bot (two daemons
never double-spend); misfire policy per routine (`skip` | `run_once` —
default `run_once`, but never catch-up *storms*); failure ⇒ backoff
[1m, 5m, 15m] then pause until next scheduled time (kills today's 30 s
retry loop); per-run timeout; every run lands in `runs.jsonl` with
run_id even on failure; daemon only executes `approval.state ==
approved` routines and logs skips. Tick stays 30 s.

---

## 8. Milestones (each ends shippable; gate = build + tests + live check)

- **0.3 Core split & hardening** (invisible, de-risking): lib/bin split;
  `Store` injection (tests pass in parallel, no env races); atomic +
  versioned persistence with `.bak`; MCP timeouts/stderr/pagination/
  pooled HTTP + structuredContent; OAuth visibility + `--client-id`.
  Gate: `cargo test` parallel green; CLI e2e unchanged (create bot →
  cofi tools → routine run → daemon 2 ticks); `~/ci-grok-apps.sh`
  without `--test-threads=1`.
- **0.4 Provider + agent engine**: `grok-shared::provider` (Ollama
  catalog/chat, OpenAI-compat chat, key-from-env); settings.json +
  `model list|set` CLI; agent loop v2 (validation, max-steps, cancel).
  Gate: mock-provider tests; ignored live-Ollama test (Forge pattern);
  `ask` preview/approve works against cofi with a *chosen* model.
- **0.5 Durable routines v2**: templates, LLM steps, schedules
  (interval/daily/weekly; cron if parser proves simple), retry/backoff,
  lock, run records, approval hash, `daily-song` migration. Gate: the
  LinkedIn-shaped demo runs end-to-end against a *fake* tool server
  (today's cofi `--stdio` as fixture): LLM-step stub → template →
  tool arg, twice, with rotation advancing and idempotency fresh.
- **0.6 GUI shell + Setup + Chat + Connections**: egui app, `.app`
  packaging script (Forge's, adapted; Developer-ID path like filemap's
  once identity is ready), first-run wizard, plan-approval chat, Doctor
  cards. TUI frozen. Gate: `.app` launches; create bot → add Suno →
  sign in → test tools entirely in GUI; screenshot-level smoke alive.
- **0.7 Tools v2 + Add-Site wizard + OAuth polish** (§5/§6.4/§6.9).
  Gate: add Replit (or a local stdio server) end-to-end in GUI; generic
  form handles enum/array/object fixtures in tests.
- **0.8 Songs panel + Routine builder + Runs + Always-on panel**
  (§6.5–6.8), templates gallery. Gate: daily-song created *and* edited
  in GUI; dry-run → approve → daemon executes a scheduled fake routine;
  LinkedIn-draft template dry-run renders correct text.
- **0.9 Release 1.0**: signed/notarized `.app` + DMG (filemap pattern),
  README rewritten as a user guide (GUI-first, CLI reference second),
  delete ratatui + `tui.rs` after a parity checklist (personal
  LaunchAgent repointed + verified), versioned migration tests from a
  real 0.2.0 state dir. 1.0 criteria: fresh-machine first run reaches a
  working Suno song + one scheduled routine with zero terminal use.

Rough sizing: 0.3 ≈ 0.4/0.5 in effort (the split touches everything but
changes no behaviour); 0.6–0.8 are the visible wins. Do not start GUI
before 0.5's engine exists — a pretty shell over static-arg routines
would still not do the LinkedIn job.

---

## 9. Decisions & risks

- **egui vs polishing ratatui:** egui. Mouse forms/dropdowns/media are
  the product; TUIs are for terminals. CLI still serves headless use.
- **Keep repo/folder/binary layout:** yes — LaunchAgent, `~/.grok-*`
  state, and user commands keep working through 0.8; `.app` migration
  is a 0.9 event with the plist updated atomically.
- **Don't merge cursor-bot:** shared *provider/cofi* code moves to
  `grok-shared`; the apps stay separate (coding chat ≠ MCP automation),
  matching the original concept split.
- **LinkedIn reality check:** there is no built-in LinkedIn integration
  and likely no official LinkedIn MCP — the user supplies an MCP URL
  (hosted or community stdio server) exactly as the Add-Site flow
  assumes. Blueprint makes that path real; it does not invent a
  LinkedIn API.
- **Unattended posting/spending:** approval-hash + dry-run-first +
  backoff + idempotency are the safety story; Suno credits and public
  posts are the two irreversible actions, both default to review.
- **Provider risk:** weak local models plan poorly (ask v1's known
  pain). Mitigations already blueprint-ed: tool-cache-grounded prompts,
  schema validation with model-visible errors, max-steps, and the
  BYOK/OpenAI-compat escape hatch. Catalog UI must never default to an
  embedding model (cursor-bot's `pick_model` rule, kept).
- **Scope creep guard:** no shell steps, no sqlite (JSONL is enough
  until Runs queries hurt), no cron in 0.5 unless trivial, no theme
  engine before 0.9.

## 10. File disposition (today → target)

| File | Verdict |
|---|---|
| `src/grok_connect_bot.rs` (1,326) | Split: `cli.rs` (commands), `model.rs`, `store.rs`, `agent.rs`, `routine.rs`, `daemon.rs`; `main.rs` thin |
| `src/tui.rs` (1,270) | Freeze; salvage `schema_props`/`parse_typed_value`/`parse_library` (+tests) into core; delete at 0.9 |
| `src/mcp.rs` (331) | Keep + harden (§5) |
| `src/oauth.rs` (533) | Keep + §5 fixes |
| `src/sites.rs` (186) | Keep probe; structured plan + wizard (§6) |
| `src/song.rs` (196) | Keep; extend result parsing for Songs panel |
| `~/grok-shared/src/lib.rs` (272) | Keep cofi; add `provider.rs` (from cursor-bot) |
| `~/grok-cursor-bot` | Provider code moves out; app itself unchanged |

*Verification for this review: `cargo test -- --test-threads=1` 8 passed;
parallel run 2 failed (env race, §1); `--check` OK (1 bot, 5 cofi tools);
LaunchAgent `com.grokconnectbot.demo` loaded with PID; live
`~/.grok-connect-bot/oauth.json` holds the Suno token (0600) with
Keychain entry absent — finding §1.7a.*

---

## 11. Implementation status (2026-12-11, sprint executed)

Product renamed to **MCPrs** (display name, GUI title, `mcprs` binary,
`MCPrs.app`). Folder, legacy `grok-connect-bot` binary, and state paths
intentionally kept: the LaunchAgent plist points at the legacy path.
User feature added beyond the original blueprint: **bot packages** —
each bot carries a display name, icon, identity color (preset palette
+ custom hex, hash-derived for legacy bots), tagline, system prompt,
daily focus, and rotating topics; the color codes the sidebar, routine
rows, and run history, and `{{bot.daily_focus}}` / `{{bot.topic}}`
inject the day's tuning into every LLM step.

Done in v0.8.0: lib+bin split (both binary names); atomic/versioned
persistence with corrupt-file recovery; MCP stdio timeouts/stderr
logs/pagination + pooled held HTTP sessions + structuredContent/
isError; OAuth `--client-id`, callback timeout, visible storage
status; provider layer in grok-shared (Ollama catalog/picking +
OpenAI-compatible BYOK, settings.json, `models`/`settings` CLI);
validated ask planning; routines v2 (tool + LLM steps, template
chaining, interval/daily/weekly/cron-lite schedules computed in
`engine.rs`, approval hash + needs-review on edit, dry-run, failure
backoff, single-flight daemon lock, run records); egui GUI with all
panels (package/overview, ask, connections, tools, songs, routines +
templates, runs, add-site, always-on, settings); `scripts/make_app.sh`;
13 parallel-safe unit tests, fmt/clippy clean.

Honestly deferred: LLM extraction of site docs (builder still uses
keyword hints + probe, now with a confirm-in-GUI step); native
provider tool-calling (validated JSON-plan kept); on-disk tool cache
(GUI caches test results per session; schemas are re-fetched live);
Developer ID signing/notarization (script supports env-driven
identity + notary profile, default is ad-hoc until a cert is wired).

---

## 12. Final 1.0.0 status (2026-12-11, completion sprint)

All deferred items from §11 are now done:

- **Native tool-calling**: `grok-shared::provider::chat_with_tools`
  (Ollama + OpenAI-compatible shapes, unit-tested parsers) with a
  bounded, validating agent loop in `src/agent.rs` (mock-tested:
  execute-then-answer, preview-executes-nothing, unknown-function
  refusal, first-turn fallback marker). Models without native tools
  fall back to the validated JSON-plan path. Live-verified with
  `qwen3:8b` (plan → kb_list → answer) and `tinyllama` (fallback).
- **LLM site extraction**: `sites::extract_from_docs` drafts
  auth/scopes/notes from fetched docs, always labeled UNVERIFIED;
  it only overrides the probe when the probe is inconclusive, and
  the GUI requires an explicit save click. Pure parser unit-tested.
  Live-verified against Replit docs (probe OAuth scopes retained,
  extraction agreed oauth).
- **On-disk tool cache**: `Conn.tool_cache` persisted in bots.json;
  `connect cache` + Doctor line + GUI Test refresh it; Ask reads
  cache first (offline-capable), Tools panel loads it instantly.
- **TUI removed**: ratatui/crossterm dropped, `src/tui.rs` deleted;
  tested helpers salvaged into `src/tools.rs`; GUI parity audited
  (incl. song Private action); `mcprs tui` is now an alias for the GUI.
- **Signing/notarization**: `dist/MCPrs.app` signed with Developer ID
  (hardened runtime + timestamp), notarized **Accepted** and stapled;
  `spctl --assess` → `accepted, source=Notarized Developer ID`
  (verified on the bundle and on a zip-extracted copy). Two real
  bugs were caught this way: hardened-runtime flags and the missing
  `CFBundlePackageType=APPL`. Distribution zip `MCPrs-1.0.0.zip`
  SHA-256 `d13b84472010a4ba1d3b67c969d169bf1424c3209cae2029a07333dbf8d85587`.
- **LaunchAgent repointed** to the bundle binary
  (`dist/MCPrs.app/Contents/MacOS/mcprs daemon demo`, PID verified via
  lock file + `ps`); daemon lock now self-heals stale PIDs after
  launchd bootout races.
- **1.0 gate**: fresh-state GUI smoke (temp home, signed bundle,
  alive, no panic), temp-home CLI e2e (package → schedule → LLM step
  → dry-run → approve → live chained run), GitHub CI green, clean
  clone `cargo test` green. Not tested: a truly fresh second machine
  (no second Mac available) — first-run GUI Setup/empty-states are
  implemented and exercised with empty temp homes.

Remaining honest limits: native tool-calling quality depends on the
chosen model (weak local models still fall back to JSON plans);
extraction is a draft by design; tool cache refresh is explicit
(no background revalidation); `~/grok-shared` is a symlink into this
repo, so cursor-bot must keep building from here.

---

## 13. Replan (2026-12-11, v1.2.0) — Tasks bot + revised public-launch order

### Salvage found on this Mac: `~/agentic-browser-v2`

The app remembered as "searches the web, creates docs/PPTs/Excel" is
**agentic-browser-v2** ("search → read → draft with Ollama → write
.docx/.xlsx/.pptx/.svg, pure stdlib"). Its design rule — *the model
supplies knowledge, code supplies structure* — is exactly right, and
its `agentic/ooxml/` writers (docx 84 + xlsx 248 + pptx 259 lines,
plus text helpers) port cleanly. Ported in v1.2 as `src/docs.rs`
(hand-rolled stored-ZIP writer, typed spreadsheet cells with
formulas/leading-zero protection, valid `screen16x9` pptx, minimal
docx styles/numbering). Not ported (future candidates):
`drawing.py`/`layout.py`/`plans.py` (SVG floorplans/orgcharts),
`decks.py` themes, `sheets.py` aggregation/group-by,
`suite.py`'s multi-artifact planner. Also surveyed:
`agentic-swiss-knife` (Streamlit/FastAPI drafting agents — pattern
only, nothing to salvage) and `agentic-coder` (voice assistant —
irrelevant).

### Shipped: Todo & Task bot (`src/tasks.rs` + GUI ✅ Tasks)

A task is a simple deliverable — email, report, info/briefing, doc,
slides, or sheet — created with a title + instructions, optionally
informed by web search (top pages read) and the local KB. Drafting
uses the configured provider with kind-specific format rules
(email gets a Subject line; slides = heading+bullets only; sheet =
markdown table only). The result lands in a formatted preview pane
with an **⬆ Share / send…** menu: copy markdown, copy HTML, save
.md/.html/.docx/.pptx/.xlsx/.csv, print (opens formatted HTML),
email (mailto: via the user's own mail app), open in default app,
open tasks folder. **No platform OAuth anywhere in this flow** —
the OS apps do the sending. CLI parity: `task add|list|do|show|export|delete`.

### Revised public-launch order

The Tasks bot changes the first-run math: a stranger can succeed
*before connecting anything* (create bot → create task → draft →
copy/send), which is the single best antidote to the P0-6
"no guided first success" obstacle. Remaining P0s from
`docs/FIRST_RUN_OBSTACLES.md`, in new order:

1. **Release + LICENSE + screenshots** (P0-1/P0-2) — publish the
   notarized zip as a GitHub Release; add MIT LICENSE; capture GUI
   shots. Half a day.
2. **First-run checklist card** (P0-6) — Overview checklist whose
   step 2 is now "Draft your first task (no account needed)".
3. **Connection edit/delete + bot delete** (P0-3), **song Play/Open**
   (P0-4), **don't-save-unreachable** in the site builder (P0-5).
4. **Platform honesty + opener fix** (P0-9).
5. Then the P1 list (Ask executes approved plan, JSON error surfacing,
   settings/env precedence disclosure, in-app model pull, job cancel).

Already closed since the obstacle review: P0-7 (LinkedIn preset +
correct tool + dry-run validation) and P0-8 for preset servers
(env names prefilled). Calendar LAN feed (PRESETS_AND_CALENDAR.md
phase 2) follows the public launch; two-way CalDAV/Google sync stays
last by design.
