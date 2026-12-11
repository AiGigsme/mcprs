# Testing MCPrs on Jetson Orin Nano 8GB (ARM64 Linux)

Goal: prove the Linux build + daemon on real ARM64 hardware (CI Linux
is x86_64; cross-compiling from macOS can't link the Wayland/X11
sysroot pieces, so on-device is the honest test).

## On the Jetson

```bash
sudo apt-get update && sudo apt-get install -y git libxkbcommon-dev \
  libxkbcommon-x11-dev libwayland-dev libx11-dev libxcb1-dev libegl1-mesa-dev
git clone https://github.com/AiGigsme/mcprs.git ~/mcprs
cd ~/mcprs
export CARGO_BUILD_JOBS=2        # 8GB RAM: avoid OOM in parallel codegen
cargo test                       # headless unit tests (no GPU init)
cargo build --release
./target/release/mcprs --check
```

Expected: tests pass; `--check` prints state/bots/cofi counts.
The GUI needs a display (Wayland/X11 session on the Jetson itself);
over SSH, stick to CLI/daemon paths.

## Daemon + calendar feed smoke test

```bash
B=./target/release/mcprs
$B bot create demo && $B connect add-cofi demo
$B routine create daily-demo demo && $B routine schedule daily-demo daily 09:00
$B routine step daily-demo cofi kb_list '{}' && $B routine approve daily-demo
$B calendar feed on
$B daemon demo &                      # serves :8787 while running
TOKEN=$(python3 -c "import json;print(json.load(open('$HOME/.grok-connect-bot/settings.json'))['calendar_token'])")
curl -s http://127.0.0.1:8787/mcprs/demo-$TOKEN.ics | head   # expect BEGIN:VCALENDAR
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:8787/mcprs/demo-wrong.ics  # expect 404
$B calendar export demo && head -5 ~/.grok-connect-bot/mcprs-demo.ics
```

## Notes

- Swap (zram) helps long `wgpu` codegen under RAM pressure; if the
  linker OOMs, drop to `CARGO_BUILD_JOBS=1`.
- Ollama on Jetson: `ollama pull llama3.2` works under JetPack
  aarch64 builds; otherwise point `OLLAMA_HOST` at your Mac's Ollama
  (remember settings.json precedence: the Settings file wins over env).
- Report back: `uname -m`, JetPack version (`cat /etc/nv_tegra_release`),
  test result line, and any linker/pkg-config errors verbatim.
