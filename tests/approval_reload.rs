use grok_connect_bot::{engine, routine_approved, routine_hash, Bot, Routine};

const ROUTINES_JSON: &str = r##"[
  {
    "name": "daily-demo",
    "bot": "demo",
    "every_mins": null,
    "steps": [
      {
        "id": "cofi-kb_list",
        "kind": "tool",
        "connection": "cofi",
        "tool": "kb_list",
        "arguments": {},
        "prompt": "",
        "model": "",
        "output_as": ""
      }
    ],
    "enabled": true,
    "schedule": {
      "kind": "daily",
      "every_mins": null,
      "at": "09:00",
      "weekdays": [],
      "expr": "",
      "misfire": "run_once"
    },
    "inputs": {},
    "approval_state": "approved",
    "approval_hash": "d10440608537033c82e82e8a6232f67bfa2fd0e71d71a009bce85e58f5d318d1",
    "retries": 0,
    "timeout_secs": 0,
    "color": ""
  }
]"##;

#[test]
fn approval_survives_reload_exact_fixture() {
    let loaded: Vec<Routine> = serde_json::from_str(ROUTINES_JSON).unwrap();
    assert_eq!(loaded.len(), 1);
    let r = &loaded[0];
    eprintln!("stored={} computed={}", r.approval_hash, routine_hash(r));
    assert_eq!(
        r.approval_hash,
        routine_hash(r),
        "hash mismatch after reload"
    );
    assert!(routine_approved(r));
    let bot = Bot {
        name: "demo".into(),
        enabled: true,
        ..Default::default()
    };
    assert!(engine::daemon_can_run(r, &bot));
}
