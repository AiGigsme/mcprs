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

## Measured results (2026-12-11, first on-device run)

Device: `tegra-ubuntu`, JetPack R36.4.7, aarch64, 6 cores, 7.4 GiB RAM,
rootfs on mmcblk (35G free), rustc 1.100.1. Reached from the Mac via
`ssh -i ~/.ssh/polybot_brev jetson@192.168.0.107` (LAN; the headless
agent shell has no LAN/mDNS visibility, but direct IP + key works).

- `cargo test` (cold, `CARGO_BUILD_JOBS=2`): **35 passed, 0 failed**
  (lib suite) in a few minutes.
- `cargo build --release`: **11m47s**, producing an `ELF 64-bit ARM
  aarch64` `mcprs`; `./mcprs --check` → `MCPrs ok … cofi_tools=5`.
- Daemon + calendar feed smoke: feed on, daemon started, correct token
  → `200` + `BEGIN:VCALENDAR`, wrong token → `404`. Daemon log shows
  the `[calendar-feed] serving … on :8787` line.

Missing on this Jetson: `libxkbcommon-dev` (sudo needs a password).
Worked around without sudo by extracting the .deb into a user sysroot:

```bash
mkdir -p ~/xkb-sysroot && cd ~/xkb-sysroot
apt-get download libxkbcommon-dev libxkbcommon-x11-dev
for f in *.deb; do dpkg-deb -x "$f" .; done
sed -i "s|^prefix=/usr|prefix=$HOME/xkb-sysroot/usr|" usr/lib/aarch64-linux-gnu/pkgconfig/*.pc
export PKG_CONFIG_PATH=$HOME/xkb-sysroot/usr/lib/aarch64-linux-gnu/pkgconfig
```

(Proper fix when sudo is available: `sudo apt-get install -y
libxkbcommon-dev libxkbcommon-x11-dev` and drop the sysroot vars.)
