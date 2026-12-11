# Contributing to MCPrs

Thanks for stopping by. MCPrs is a single-author, local-first Rust app;
small, focused PRs are easiest to land.

## Build & test

```bash
cargo build --release        # mcprs + legacy grok-connect-bot binaries
cargo test                   # unit tests (parallel-safe)
./scripts/make_app.sh --zip  # macOS .app bundle (ad-hoc signed by default)
```

The full local gate (fmt + clippy + tests for `grok-shared`,
`grok-cursor-bot`, and this crate) is `~/ci-grok-apps.sh` on the
maintainer's machine; in CI terms:

```bash
cargo fmt --check
cargo clippy -- -D warnings
cargo test
```

## Ground rules

- **Rust only**, no new runtime dependencies without a reason (the
  document writers are deliberately dependency-free).
- **Never print or store secrets.** Tokens live in the OS keychain
  (0600 file fallback) and are never logged. API keys are referenced
  by env-var *name* only.
- **Model proposes, human approves**: anything that mutates the
  outside world goes through preview/approval (routine approval
  hashes, Ask plan previews).
- Keep CLI and GUI in parity: new GUI actions should also exist as
  CLI commands where scripting makes sense, and vice versa.
- Update `CHANGELOG.md` and the relevant doc (`docs/BLUEPRINT.md`
  for design changes) in the same PR.

## Reporting bugs

Use the bug template (.github/ISSUE_TEMPLATE). Please include:
`mcprs --check` output, your OS, and the exact command/click path —
**never paste tokens or your `~/.grok-connect-bot/oauth.json`**.
`mcprs doctor <bot> <connection>` prints safe diagnostics.
