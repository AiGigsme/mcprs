#Requires -Version 5.1
<#
.SYNOPSIS
  MCPrs Windows verification: refresh source, cargo test, release build,
  --check (both GROK_CONNECT_HOME modes), optional calendar-feed smoke and
  optional interactive GUI launch test.

.DESCRIPTION
  Run ON the Windows PC (not over SSH stdin — long block-structured scripts
  piped via `powershell -Command -` intermittently lose output over SSH;
  executing a script FILE avoids that entirely):

    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify-windows.ps1
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify-windows.ps1 -FeedSmoke -GuiTest

  Prerequisites (already present on the reference PC, DESKTOP-RTLN2PH):
  Rust 1.100.1 GNU toolchain in %USERPROFILE%\.cargo\bin and WinLibs MinGW in
  %USERPROFILE%\winlibs\mingw64\bin (its dlltool/gcc/as are REQUIRED on PATH —
  the rustup-bundled dlltool alone fails). Downloads use curl.exe because
  Invoke-WebRequest silently dies over SSH on this PC. The GUI test must use
  an interactive scheduled task: launching from an SSH (session-0) shell
  fails the wgpu surface.
#>
param(
    [switch]$SkipRefresh,
    [switch]$FeedSmoke,
    [switch]$GuiTest
)

$ErrorActionPreference = 'Continue'
$Repo = "$env:USERPROFILE\mcprs-src\mcprs-main"
$Exe = Join-Path $Repo 'target\release\mcprs.exe'
$fail = 0

# Required on every cargo invocation on this PC (see docs/WINDOWS.md).
$env:PATH = "$HOME\winlibs\mingw64\bin;$HOME\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$HOME\.cargo\bin;$env:PATH"
$env:CARGO_BUILD_JOBS = "2"

if (-not $SkipRefresh) {
    Write-Output "--- refresh source zip (keeps warm target/) ---"
    curl.exe -sS -L -o "$env:TEMP\mcprs2.zip" https://github.com/AiGigsme/mcprs/archive/refs/heads/main.zip
    if ($LASTEXITCODE -ne 0) { Write-Output "FAIL curl exit=$LASTEXITCODE"; $fail = 1 }
    Expand-Archive -Force -Path "$env:TEMP\mcprs2.zip" -DestinationPath "$env:USERPROFILE\mcprs-src"
    # Zip-timestamp trap: GitHub zips carry commit-time mtimes, which can be
    # OLDER than artifacts already in target/ — Cargo's mtime fingerprints then
    # skip changed path-deps (e.g. grok-shared) and silently link stale code
    # (measured 2026-12-13: kb_dir fallback compiled green on macOS, yet the
    # Windows binary/test still ran the old relative-"knowledge" code).
    # Touching all Rust sources forces the refreshed code to recompiled.
    Get-ChildItem "$env:USERPROFILE\mcprs-src\mcprs-main" -Recurse -Include *.rs,*.toml | ForEach-Object { $_.LastWriteTime = Get-Date }
}

Set-Location $Repo

Write-Output "--- cargo test ---"
cargo test
Write-Output "cargo test EXIT=$LASTEXITCODE"
if ($LASTEXITCODE -ne 0) { $fail = 1 }

Write-Output "--- cargo build --release ---"
cargo build --release
Write-Output "cargo build EXIT=$LASTEXITCODE"
if ($LASTEXITCODE -ne 0) { $fail = 1 }
if (Test-Path $Exe) { Write-Output "exe=$Exe bytes=$((Get-Item $Exe).Length)" } else { Write-Output "FAIL exe missing"; $fail = 1 }

Write-Output "--- --check (GROK_CONNECT_HOME unset: USERPROFILE fallback) ---"
Remove-Item Env:GROK_CONNECT_HOME -ErrorAction SilentlyContinue
& $Exe --check
Write-Output "--check EXIT=$LASTEXITCODE"
if ($LASTEXITCODE -ne 0) { $fail = 1 }

$env:GROK_CONNECT_HOME = "$env:TEMP\mcprs-win-home"
Write-Output "--- --check (GROK_CONNECT_HOME=$env:GROK_CONNECT_HOME) ---"
& $Exe --check
Write-Output "--check EXIT=$LASTEXITCODE"
if ($LASTEXITCODE -ne 0) { $fail = 1 }

if ($FeedSmoke) {
    Write-Output "--- feed smoke (temp home above) ---"
    $bots = & $Exe bot list 2>&1
    Write-Output ($bots -join "`n")
    if (($bots -join "`n") -notmatch 'demo') {
        & $Exe bot create demo
        Write-Output "bot create EXIT=$LASTEXITCODE"
    }
    & $Exe connect add-cofi demo
    Write-Output "connect add-cofi EXIT=$LASTEXITCODE"
    & $Exe routine create wincheck demo --every 1440
    Write-Output "routine create EXIT=$LASTEXITCODE (already-exists is ok)"
    & $Exe routine step wincheck cofi kb_list '{}'
    Write-Output "routine step EXIT=$LASTEXITCODE"
    & $Exe routine run wincheck --yes
    Write-Output "routine run EXIT=$LASTEXITCODE"
    & $Exe calendar feed on demo
    Write-Output "calendar feed on EXIT=$LASTEXITCODE"

    $url = (& $Exe calendar feed url demo | Select-Object -Last 1).Trim()
    Write-Output "feed_url_masked=$($url -replace 'demo-[0-9a-f]{8,}', 'demo-<token>')"

    Get-Process mcprs -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 1
    $daemon = Start-Process $Exe -ArgumentList 'daemon','demo' -WorkingDirectory (Get-Location) -RedirectStandardOutput "$env:TEMP\mcprs-win-daemon.out.log" -RedirectStandardError "$env:TEMP\mcprs-win-daemon.err.log" -PassThru
    Write-Output "daemon_pid=$($daemon.Id)"
    Start-Sleep -Seconds 3
    $alive = Get-Process -Id $daemon.Id -ErrorAction SilentlyContinue
    Write-Output "daemon_alive=$([bool]$alive)"
    Write-Output "--- curl correct token (expect VCALENDAR body) ---"
    curl.exe -s -w "`nHTTP_CODE:%{http_code}`n" $url | Select-Object -First 3
    $wrongUrl = $url -replace 'demo-[0-9a-f]+', 'demo-00000000000000000000000000000000'
    Write-Output "--- curl wrong token (expect HTTP 404) ---"
    curl.exe -s -w "`nHTTP_CODE:%{http_code}`n" $wrongUrl | Select-Object -First 3
    Stop-Process -Id $daemon.Id -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 1
    $still = Get-Process -Id $daemon.Id -ErrorAction SilentlyContinue
    Write-Output "daemon_stopped=$(-not [bool]$still)"
    Get-Content "$env:TEMP\mcprs-win-daemon.out.log" -Tail 4 -ErrorAction SilentlyContinue
    Get-Content "$env:TEMP\mcprs-win-daemon.err.log" -Tail 4 -ErrorAction SilentlyContinue
}

if ($GuiTest) {
    Write-Output "--- GUI launch via interactive scheduled task ---"
    & schtasks /create /tn mcprs-gui-test /tr "cmd /c $Exe > %TEMP%\mcprs-gui.out.log 2>&1" /sc once /st 23:59 /rl highest /f
    & schtasks /run /tn mcprs-gui-test /i
    Start-Sleep -Seconds 15
    Get-Process mcprs -ErrorAction SilentlyContinue | Select-Object Id, SessionId, MainWindowTitle, MainWindowHandle, Responding | Format-List
    Write-Output "note: alive + Responding in a Console session is the pass criterion; MainWindowTitle may read empty while the desktop is locked."
    Get-Process mcprs -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 1
    $left = Get-Process mcprs -ErrorAction SilentlyContinue
    Write-Output "gui_stopped=$(-not [bool]$left)"
    & schtasks /delete /tn mcprs-gui-test /f
    Get-Content "$env:TEMP\mcprs-gui.out.log" -Tail 5 -ErrorAction SilentlyContinue
}

Write-Output "VERIFY_EXIT=$fail"
exit $fail
