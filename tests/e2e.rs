//! End-to-end CLI tests: drive the real `mcprs` binary in a temp home.
//! No network/Ollama needed — cofi tools, routines, daemon ticks, task
//! export formats, and state export/import roundtrip.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn run(home: &Path, kb: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mcprs"))
        .env("GROK_CONNECT_HOME", home)
        .env("GROK_KB_DIR", kb)
        .args(args)
        .output()
        .expect("run mcprs binary")
}

fn ok(home: &Path, kb: &Path, args: &[&str]) -> String {
    let out = run(home, kb, args);
    assert!(
        out.status.success(),
        "args={args:?} failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn cli_cofi_routine_daemon_task_and_state_flow() {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let dir: PathBuf =
        std::env::temp_dir().join(format!("mcprs-e2e-flow-{}-{secs}", std::process::id()));
    let home = dir.join("home");
    let kb = dir.join("kb");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&kb).unwrap();
    std::fs::write(
        kb.join("note.md"),
        "# Note\n\nThe secret word is marmalade and routines matter.\n",
    )
    .unwrap();

    // bot + built-in cofi connection
    ok(&home, &kb, &["bot", "create", "demo"]);
    ok(&home, &kb, &["connect", "add-cofi", "demo"]);
    let tools = ok(&home, &kb, &["tools", "demo", "cofi"]);
    assert!(tools.contains("kb_search"), "{tools}");
    let found = ok(
        &home,
        &kb,
        &[
            "call",
            "demo",
            "cofi",
            "kb_search",
            "{\"query\":\"marmalade\"}",
            "--yes",
        ],
    );
    assert!(found.contains("marmalade"), "{found}");

    // routine: create, step, run, approve, daemon ticks append runs
    ok(&home, &kb, &["routine", "create", "daily", "demo"]);
    ok(
        &home,
        &kb,
        &["routine", "step", "daily", "cofi", "kb_list", "{}"],
    );
    let ran = ok(&home, &kb, &["routine", "run", "daily", "--yes"]);
    assert!(ran.contains("kb_list"), "{ran}");
    ok(&home, &kb, &["routine", "approve", "daily"]);
    let daemon_out = ok(
        &home,
        &kb,
        &["daemon", "demo", "--ticks", "2", "--tick-secs", "1"],
    );
    assert!(
        daemon_out.contains("Daemon stopped after 2 tick"),
        "{daemon_out}"
    );
    let runs = std::fs::read_to_string(home.join("runs.jsonl")).unwrap();
    assert!(
        runs.lines().count() >= 3,
        "runs.log lines: {}",
        runs.lines().count()
    );

    // task: add, export-before-draft must fail, seed a result, export formats
    let added = ok(
        &home,
        &kb,
        &[
            "task",
            "add",
            "demo",
            "Quarterly notes",
            "--kind",
            "report",
            "--prompt",
            "summarize the quarter",
        ],
    );
    let task_id = added
        .split_whitespace()
        .nth(1)
        .expect("task id in add output")
        .to_string();
    let early = run(
        &home,
        &kb,
        &["task", "export", &task_id, "--format", "docx"],
    );
    assert!(!early.status.success(), "export before draft must fail");

    let tasks_path = home.join("tasks.json");
    let mut tasks_text = std::fs::read_to_string(&tasks_path).unwrap();
    let seeded = "\"result\": \"# Notes\\n\\n| A | B |\\n|---|---|\\n| 1 | 2 |\\n\"";
    assert!(tasks_text.contains("\"result\": \"\""), "{tasks_text}");
    tasks_text = tasks_text.replacen("\"result\": \"\"", seeded, 1);
    tasks_text = tasks_text.replacen("\"status\": \"todo\"", "\"status\": \"done\"", 1);
    std::fs::write(&tasks_path, tasks_text).unwrap();

    for fmt in ["docx", "xlsx", "pptx", "html", "md"] {
        let out = ok(&home, &kb, &["task", "export", &task_id, "--format", fmt]);
        let path = out.rsplit("→").next().unwrap().trim();
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{fmt} export at {path}: {e}"));
        if fmt == "md" {
            assert!(String::from_utf8_lossy(&bytes).contains("Notes"), "{fmt}");
        } else if fmt == "html" {
            assert!(String::from_utf8_lossy(&bytes).contains("<table>"), "{fmt}");
        } else {
            assert_eq!(&bytes[..2], b"PK", "{fmt} should be a zip/OOXML file");
        }
    }

    // state export -> delete bot -> import restores it
    let zip_path = dir.join("state.zip");
    ok(&home, &kb, &["state", "export", zip_path.to_str().unwrap()]);
    let zip_bytes = std::fs::read(&zip_path).unwrap();
    assert_eq!(&zip_bytes[..2], b"PK");
    ok(&home, &kb, &["bot", "delete", "demo"]);
    let gone = ok(&home, &kb, &["bot", "list"]);
    assert!(!gone.contains("demo"), "{gone}");
    ok(&home, &kb, &["state", "import", zip_path.to_str().unwrap()]);
    let back = ok(&home, &kb, &["bot", "list"]);
    assert!(back.contains("demo"), "{back}");

    let _ = std::fs::remove_dir_all(&dir);
}
