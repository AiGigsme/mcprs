# Windows runbook

Everything learned running MCPrs on the reference Windows PC
(**DESKTOP-RTLN2PH**, Windows 10 Pro x86_64, user `lgjho`, Tailscale
`100.88.37.125`, ~13 ms direct). Verified end-to-end 2026-12-13 (1.6.1, re-verified 1.6.2).

## Connection

```sh
ssh -i ~/.ssh/polybot_brev -o BatchMode=yes lgjho@100.88.37.125
```

LAN SSH times out (sshd/firewall) — use the Tailscale address. The default
shell is `cmd.exe`. Host key is already trusted in `~/.ssh/known_hosts`.

## Prerequisites (do not reinstall if present)

- **Rust 1.100.1 GNU toolchain** at `%USERPROFILE%\.cargo\bin` (rustup minimal profile).
- **WinLibs MinGW** at `%USERPROFILE%\winlibs\mingw64\bin` — provides the working
  `dlltool`/`gcc`/`as`. The rustup-bundled dlltool alone fails; WinLibs must be first on PATH.

Every cargo invocation needs this prefix first:

```powershell
$env:PATH = "$HOME\winlibs\mingw64\bin;$HOME\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$HOME\.cargo\bin;$env:PATH"
$env:CARGO_BUILD_JOBS = "2"
```

## Shell quirks on this PC (measured, not guessed)

- **`Invoke-WebRequest` silently dies over SSH** — use `curl.exe` for downloads.
- **Long PowerShell scripts fed on stdin (`powershell -Command -`) intermittently
  produce no output at all** (block-structured scripts with functions/if/try blocks are
  the proven casualties; short flat statement sequences were reliable). Prefer running
  a script **file**: `powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify-windows.ps1`
  (see below), or decompose remote work into short flat commands. When a script returns
  empty, don't assume it didn't run — verify side effects (`tasklist`, service state)
  with a separate flat command before repeating anything.
- GUI processes cannot launch from an SSH session (session-0 has no wgpu surface —
  the process may sit alive but windowless). Use an interactive scheduled task (below).

## Source refresh (keeps the warm target/)

> **Zip-timestamp trap (measured 2026-12-13):** GitHub zips carry commit-time
> mtimes. If those are *older* than the artifacts already in `target/`, Cargo's
> mtime fingerprints consider path-dependencies (e.g. `grok-shared`) unchanged
> and link the **stale** rlib — the binary then silently runs old code while
> the refreshed sources sit on disk (this bit the 1.6.2 KB-fallback fix: green
> on macOS, stale on the PC until sources were touched). After every
> `Expand-Archive`, touch the Rust sources so refreshed code recompiles:
>
> ```powershell
> Get-ChildItem "$env:USERPROFILE\mcprs-src\mcprs-main" -Recurse -Include *.rs,*.toml |
>   ForEach-Object { $_.LastWriteTime = Get-Date }
> ```
>
> `scripts/verify-windows.ps1` does this for you. Symptom to watch for: a fix
> that passes tests on macOS but whose binary misbehaves on the PC with no
> rebuild error anywhere.

```powershell
curl.exe -sS -L -o "$env:TEMP\mcprs2.zip" https://github.com/AiGigsme/mcprs/archive/refs/heads/main.zip
Expand-Archive -Force -Path "$env:TEMP\mcprs2.zip" -DestinationPath "$env:USERPROFILE\mcprs-src"
```

## Build & test

```powershell
# PATH prefix above first!
Set-Location "$env:USERPROFILE\mcprs-src\mcprs-main"
cargo test            # 36 unit + 1 e2e at 1.6.x, EXIT=0
cargo build --release # target\release\mcprs.exe (~38 MB)
```

## State home & knowledge base

- State dir resolution: `$GROK_CONNECT_HOME`, else `%USERPROFILE%\.grok-connect-bot`
  (Windows has no `HOME`; the fallback is in `home()`).
- `--check` prints the resolved state dir and KB dir. KB resolution order:
  `$GROK_KB_DIR` → `~/tools/knowledge` (HOME or USERPROFILE) →
  `$GROK_CONNECT_HOME/knowledge` → `./knowledge` (cwd-relative, last resort).
  On a bare Windows rig there is no `~/tools`, so either set `GROK_KB_DIR` or seed
  `<state-home>\knowledge\*.md` — otherwise `cofi.kb_list` correctly reports the KB
  empty/missing and names the path it tried.
- Tokens that need real randomness (PKCE/state/calendar) use `BCryptGenRandom`
  on Windows (no `/dev/urandom`); never time-derived.

## Calendar feed smoke

```powershell
# temp state home so the real profile is untouched:
$env:GROK_CONNECT_HOME = "$env:TEMP\mcprs-win-home"
& .\target\release\mcprs.exe bot create demo
& .\target\release\mcprs.exe connect add-cofi demo
& .\target\release\mcprs.exe routine create wincheck demo --every 1440
& .\target\release\mcprs.exe routine step wincheck cofi kb_list '{}'
& .\target\release\mcprs.exe routine run wincheck --yes
& .\target\release\mcprs.exe calendar feed on demo      # binds at daemon startup, port 8787
& .\target\release\mcprs.exe calendar feed url demo     # capability URL (keep secret!)
```

Start the daemon (`mcprs.exe daemon demo`, redirect logs to `%TEMP%`), then:

```powershell
curl.exe -s <url-from-feed-url>        # expect BEGIN:VCALENDAR …
curl.exe -s <url-with-wrong-token>     # expect HTTP 404
```

The settings token lives in `settings.json` (`calendar_token`), but the supported
way to retrieve the URL is `calendar feed url <bot>` — don't go reading secrets out
of files when a command prints the capability link for you. New routines are
`needs review`: they run manually with `--yes` but are skipped unattended until
approved/enabled — by design, not a hang.

## GUI launch test (interactive session required)

```cmd
schtasks /create /tn mcprs-gui-test /tr "cmd /c C:\Users\lgjho\mcprs-src\mcprs-main\target\release\mcprs.exe > %TEMP%\mcprs-gui.out.log 2>&1" /sc once /st 23:59 /rl highest /f
schtasks /run /tn mcprs-gui-test /i
```

Wait ~15s, then verify from a second shell:

```powershell
Get-Process mcprs | Select-Object Id, SessionId, MainWindowTitle, MainWindowHandle, Responding
```

Pass = process **alive in a Console session (SessionId ≠ 0) and Responding**,
task status Running. `MainWindowTitle`/`MainWindowHandle` may read empty while the
desktop is locked (egui sets the title "MCPrs" in code; a locked session may never
surface a top-level window handle) — that alone is not a failure; confirm visually
at the PC if in doubt. Cleanup always:

```cmd
taskkill /IM mcprs.exe /F
schtasks /delete /tn mcprs-gui-test /f
```

## One-shot verification

`scripts/verify-windows.ps1` (repo root of the checkout on the PC) runs the whole
sequence — refresh, test, release build, `--check` both modes, and with switches
`-FeedSmoke` / `-GuiTest` the feed and GUI checks including cleanup. Run it as a
file (above), not via stdin heredoc. Exit code 0 only if test/build/check all pass;
individual step results print inline.
