# MCPrs

**Bots that connect, work, and repeat.** Create a bot package, connect it
to MCP servers (Suno, Replit, LinkedIn via your MCP, local stdio servers…),
pick a local or hosted model, give it daily routines — then open MCPrs any
morning, see the whole package in its own color, retune what it does today,
save, close the app, and it goes about its job. All Rust, local-first,
no Python needed. (Folder and legacy binary keep the old
`grok-connect-bot` name so existing LaunchAgents keep working.)

## Download (macOS)

Signed + notarized build: **[MCPrs-1.2.0.zip](https://github.com/AiGigsme/mcprs/releases)** —
download, unzip, move `MCPrs.app` to Applications, open. No Gatekeeper
warnings. Other platforms: build from source below.

![MCPrs bot package overview with first-run checklist](docs/screenshots/overview.png)

**Platforms:** macOS is the primary target (Keychain token storage,
LaunchAgent always-on daemon, OS share/print/email handoffs). Linux and
Windows build and run the GUI from source; browser sign-in uses
`xdg-open`/`start`, and the always-on daemon runs as a plain
`mcprs daemon <bot>` process (no LaunchAgent) under your own supervisor.

## Open the app

```bash
./target/release/mcprs          # or dist/MCPrs.app once packaged
```

No command opens the GUI. `mcprs tui` is kept as an alias and opens the GUI (the terminal screen was removed in 1.0 — GUI parity checked).

### Bot packages (the home screen)

Each bot is a total package: **display name, icon, identity color,
tagline, system prompt, daily focus, and rotating topics**, plus its
connections and routines. The color follows the bot everywhere
(sidebar, routine rows, run history). Retune focus/topics in the
morning; LLM routine steps read them as `{{bot.daily_focus}}` and
`{{bot.topic}}` (rotates daily through your topic list). Pause a bot
and the daemon stands down for it immediately.

## Quick start (GUI or CLI — same state)

```bash
B=./target/release/mcprs
$B bot create demo
$B bot package demo --name "Demo Bot" --icon 🎵 --color "#8B5CF6" --focus "Cheerful acoustic songs about robots" --add-topic robots --add-topic space travel
$B connect add-cofi demo
$B connect add-suno demo
$B login demo suno            # browser sign-in, token held + refreshed
$B models                     # your Ollama catalog + effective chat model
$B tools demo suno            # discover real tools/schemas from the server
```

Ask the bot (model plans tool calls; preview first, `--yes` to run):

```bash
$B ask demo "list my notes about marmalade"
$B ask demo "list my notes about marmalade" --yes
```

Model choice lives in **Settings** (GUI) or `settings.json`:
Ollama by default (catalog-aware — never picks an embedding model),
or any OpenAI-compatible endpoint with the key read from an env var
whose *name* you configure (`$B settings set-provider openai-compat https://api.x.ai/v1 --key-env GROK_API_KEY`).

## Popular presets (one click)

GUI **Connections → Popular presets**, or CLI `mcprs connect presets` /
`mcprs connect add-<id> <bot>`:

- **One-click sign-in (official hosted):** Suno, Replit, GitHub, Notion,
  Figma, Meta Ads (`mcp.facebook.com/ads`), TikTok Social MCP.
- **Official but advanced:** Google Calendar — Google's remote MCP needs
  *your own* Google OAuth client; see `docs/PRESETS_AND_CALENDAR.md`
  (which also explains MCPrs' built-in `.ics` calendar export:
  `mcprs calendar export <bot>` — import once into iOS/Android/Outlook).
- **Community servers (npx/uvx, env keys):** LinkedIn
  (`linkedin-mcp-server`), YouTube (`zubeid-youtube-mcp-server`),
  X (`x-twitter-mcp`), Spotify (`@xavifabregat/spotify-mcp`),
  Instagram/Facebook Pages (`meta-mcp`, clone first).

Honesty note: Meta, Google, TikTok and X all restrict or meter API
access on their side — presets prefill everything MCPrs controls
(endpoint, auth type, env names), but your account/app approval still
decides what tools appear.

## Routines — durable daily work

A routine is a saved step list. Steps are **tool calls** or **LLM
template steps**, and outputs chain between steps:

```bash
# Daily LinkedIn post: topic rotates, model drafts, tool posts.
# One-time: create a LinkedIn Developer app (redirect
# http://localhost:8585/callback), export its client id/secret, add
# the community preset, and sign in via its linkedin_auth_start tool.
export LINKEDIN_CLIENT_ID=… LINKEDIN_CLIENT_SECRET=…
$B connect add-linkedin demo
$B routine create daily-post demo
$B routine schedule daily-post daily 09:00
$B routine llm-step daily-post draft "Write a short LinkedIn post about {{bot.topic}}. Today's focus: {{bot.daily_focus}}" --output-as post_text
$B routine step daily-post linkedin linkedin_post_create '{"text":"{{steps.draft.output}}"}'
$B routine dry-run daily-post     # renders + verifies the wiring, calls nothing
$B routine approve daily-post     # daemon may now run it unattended
```

Schedules: `interval <mins>`, `daily HH:MM`, `weekly 1,3,5 09:00`
(0=Mon), `cron "0 9 * * 1-5"`. In the GUI, Routines has a step builder,
schedule editor, approval badge, and one-click templates
(*Daily post (draft)*, *Daily song*).

Safety model: the daemon only runs routines that are **enabled and
approved for their exact current definition** — editing any step or
schedule flips a routine to *needs review* until you approve again.
Failures back off (1m → 5m → 15m → next slot; never a hot loop), runs
are recorded in `runs.jsonl` with per-step results, and a fresh
`idempotency_key` is minted per run (Suno credits are never spent twice
on a retry).

Always-on:

```bash
$B daemon install demo     # LaunchAgent: at login, kept alive
$B daemon status demo
$B daemon demo             # or run the daemon directly in a terminal
```

## Songs (Suno)

```bash
$B song demo create --description "happy robot song" --wait --publish
$B song demo create --lyrics @lyrics.txt --style "acoustic folk, warm female vocal" --title "Robot Song" --publish
$B song demo publish SONG-ID --remix
$B song demo show SONG-ID
$B song demo edit SONG-ID --title "New Title" --lyrics @new.txt
```

The GUI **Songs** panel does the same with library refresh, and
publish/show actions per song.

## Add any site (MCP url + docs url)

GUI **Add a site** (or CLI `connect build <bot> <name> <mcp-url> [docs-url]`):
MCPrs reads the docs for login clues, probes the MCP url unauthenticated
to learn the auth type (none / OAuth+scopes / token), and saves the
connection. Then sign in once (browser for OAuth; `--client-id X` for
servers without dynamic registration; `--token-env VAR` for token
servers) and the site works in Tools, Ask, and routines like any other.
Local servers: `connect add-stdio <bot> <name> -- npx -y some-mcp-server`.

`$B doctor <bot>` shows per-connection health, safe token info
(type/scope/expiry, storage: Keychain vs 0600 file fallback), and tool
counts. Token values are never printed.

## Build, test, package

```bash
cargo build --release       # both `mcprs` and legacy `grok-connect-bot`
cargo test                  # parallel-safe
./scripts/make_app.sh --zip # dist/MCPrs.app (+ zip)
CODESIGN_IDENTITY="Developer ID Application: …" NOTARY_PROFILE=mcprs-notary ./scripts/make_app.sh
```

State lives in `~/.grok-connect-bot` (`GROK_CONNECT_HOME` to move it):
`bots.json` (packages + connections), `routines.json`, `settings.json`,
`runs.jsonl`, `oauth.json` (0600 fallback only — Keychain preferred),
`daemon_state.json`. Saves are atomic; corrupt files are moved aside
to `*.corrupt-<epoch>` and reported, never silently wiped.

Built-in tools (connection `cofi`, pure Rust in `grok-shared`):
`web_search`, `read_page`, `kb_search`, `kb_list`, `ask_llm`
(notes in `~/tools/knowledge`, override with `GROK_KB_DIR`).
The sibling coding app is `~/grok-cursor-bot`; both share `grok-shared`.
Full design history and rationale: `docs/BLUEPRINT.md`.
