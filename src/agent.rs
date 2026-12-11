//! Agent loop: native provider tool-calling first (Ollama /
//! OpenAI-compatible), validated JSON-plan fallback for models without
//! tool support. Every planned call is checked against the bot's real
//! tools before execution; rounds are bounded; results feed back into
//! the conversation until the model answers in text.
use grok_shared::provider::{ChatMessage, ChatOutcome, ToolCallData, ToolSpec};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct PlannedCall {
    pub connection: String,
    pub tool: String,
    pub arguments: serde_json::Value,
}

#[derive(Default, Debug)]
pub struct AgentResult {
    pub answer: String,
    pub results: Vec<String>,
    pub calls_made: Vec<String>,
    /// Pretty JSON plan when mode is Preview.
    pub preview: Option<String>,
    pub used_native: bool,
}

fn sanitize_part(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Function name for a (connection, tool) pair, unique within `taken`.
pub fn fn_name_for(
    connection: &str,
    tool: &str,
    taken: &HashMap<String, (String, String)>,
) -> String {
    let base = format!("{}_{}", sanitize_part(connection), sanitize_part(tool));
    let mut name = base.clone();
    let mut i = 2;
    while let Some((c, t)) = taken.get(&name) {
        if c == connection && t == tool {
            break;
        }
        name = format!("{base}_{i}");
        i += 1;
    }
    name
}

/// Build provider tool specs + the reverse map fn_name -> (conn, tool).
pub fn build_tool_specs(
    tools: &[(String, serde_json::Value)],
) -> (Vec<ToolSpec>, HashMap<String, (String, String)>) {
    let mut specs = Vec::new();
    let mut map: HashMap<String, (String, String)> = HashMap::new();
    for (conn, t) in tools {
        let tool_name = t
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or("?")
            .to_string();
        let fname = fn_name_for(conn, &tool_name, &map);
        map.insert(fname.clone(), (conn.clone(), tool_name.clone()));
        specs.push(ToolSpec {
            name: fname,
            description: t
                .get("description")
                .and_then(|d| d.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("{conn}.{tool_name}")),
            parameters: t
                .get("inputSchema")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({"type": "object", "properties": {}})),
        });
    }
    (specs, map)
}

pub fn validate_planned(calls: &[PlannedCall], valid: &[(String, String)]) -> Result<(), String> {
    if calls.len() > 16 {
        return Err("model planned more than 16 calls; refusing. Ask for a smaller task.".into());
    }
    for c in calls {
        if !valid
            .iter()
            .any(|(cn, tn)| cn == &c.connection && tn == &c.tool)
        {
            return Err(format!(
                "model planned {}.{}, which is not a real tool on this bot. Refusing to run it. Valid tools: {}",
                c.connection,
                c.tool,
                valid
                    .iter()
                    .map(|(cn, tn)| format!("{cn}.{tn}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    Ok(())
}

const MAX_ROUNDS: usize = 8;

/// Run the native tool-calling loop.
///
/// `turn` performs one model call; `exec` runs one validated tool call.
/// On the first turn, a provider error is returned prefixed with
/// `native-failed:` so the caller can fall back to JSON planning.
/// In preview mode (`execute == false`) the first round's calls are
/// returned as a plan and nothing runs.
pub fn run_loop<F, E>(
    mut turn: F,
    mut exec: E,
    mut history: Vec<ChatMessage>,
    specs: &[ToolSpec],
    map: &HashMap<String, (String, String)>,
    valid: &[(String, String)],
    execute: bool,
) -> Result<AgentResult, String>
where
    F: FnMut(&[ChatMessage], &[ToolSpec]) -> Result<ChatOutcome, String>,
    E: FnMut(&str, &str, &serde_json::Value) -> Result<String, String>,
{
    let mut result = AgentResult {
        used_native: true,
        ..Default::default()
    };
    for round in 0..MAX_ROUNDS {
        let outcome = match turn(&history, specs) {
            Ok(o) => o,
            Err(e) => {
                if round == 0 {
                    return Err(format!("native-failed: {e}"));
                }
                return Err(e);
            }
        };
        if outcome.tool_calls.is_empty() {
            result.answer = outcome.text;
            return Ok(result);
        }
        // Map + validate before anything executes.
        let mut planned: Vec<PlannedCall> = Vec::new();
        for tc in &outcome.tool_calls {
            let Some((conn, tool)) = map.get(&tc.name) else {
                return Err(format!(
                    "model called unknown function {}; refusing. Known functions: {}",
                    tc.name,
                    specs
                        .iter()
                        .map(|s| s.name.clone())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            };
            planned.push(PlannedCall {
                connection: conn.clone(),
                tool: tool.clone(),
                arguments: tc.arguments.clone(),
            });
        }
        validate_planned(&planned, valid)?;
        if !execute {
            let calls_json: Vec<serde_json::Value> = planned
                .iter()
                .map(|c| {
                    serde_json::json!({"connection": c.connection, "tool": c.tool, "arguments": c.arguments})
                })
                .collect();
            result.preview = Some(
                serde_json::to_string_pretty(&serde_json::json!({"calls": calls_json}))
                    .unwrap_or_default(),
            );
            return Ok(result);
        }
        history.push(ChatMessage::assistant_calls(
            outcome.tool_calls.clone(),
            outcome.text.clone(),
        ));
        for (call, tc) in planned.iter().zip(outcome.tool_calls.iter()) {
            let label = format!("{}.{}", call.connection, call.tool);
            match exec(&call.connection, &call.tool, &call.arguments) {
                Ok(text) => {
                    result.results.push(format!(
                        "{label} -> {}",
                        text.chars().take(1200).collect::<String>()
                    ));
                    result.calls_made.push(label);
                    let capped: String = text.chars().take(4000).collect();
                    history.push(ChatMessage::tool_result(&tc.id, capped));
                }
                Err(e) => {
                    result.results.push(format!("{label} FAILED -> {e}"));
                    result.calls_made.push(format!("{label} FAILED"));
                    history.push(ChatMessage::tool_result(&tc.id, format!("FAILED: {e}")));
                }
            }
        }
    }
    Err(format!(
        "agent stopped after {MAX_ROUNDS} tool rounds without a final answer. Calls so far: {}",
        result.calls_made.join(", ")
    ))
}

#[allow(dead_code)]
fn _t(_: ToolCallData) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn sample_tools() -> Vec<(String, serde_json::Value)> {
        vec![(
            "cofi".into(),
            serde_json::json!({"name": "kb_list", "description": "list notes", "inputSchema": {"type": "object", "properties": {}}}),
        )]
    }

    #[test]
    fn fn_names_sanitize_and_stay_unique() {
        let (specs, map) = build_tool_specs(&[
            (
                "suno".into(),
                serde_json::json!({"name": "audio-create", "inputSchema": {}}),
            ),
            (
                "suno".into(),
                serde_json::json!({"name": "audio_create", "inputSchema": {}}),
            ),
        ]);
        assert_eq!(specs.len(), 2);
        assert_ne!(specs[0].name, specs[1].name);
        assert_eq!(
            map.get(&specs[0].name).unwrap(),
            &("suno".to_string(), "audio-create".to_string())
        );
    }

    #[test]
    fn loop_executes_then_answers() {
        let tools = sample_tools();
        let (specs, map) = build_tool_specs(&tools);
        let valid = vec![("cofi".to_string(), "kb_list".to_string())];
        let fn_name = specs[0].name.clone();
        let seen: RefCell<Vec<String>> = RefCell::new(vec![]);
        let mut rounds = 0;
        let turn = |history: &[ChatMessage], _specs: &[ToolSpec]| -> Result<ChatOutcome, String> {
            for m in history {
                seen.borrow_mut().push(format!(
                    "{}:{}",
                    m.role,
                    m.content.chars().take(40).collect::<String>()
                ));
            }
            rounds += 1;
            if rounds == 1 {
                Ok(ChatOutcome {
                    text: String::new(),
                    tool_calls: vec![ToolCallData {
                        id: "c1".into(),
                        name: fn_name.clone(),
                        arguments: serde_json::json!({}),
                    }],
                })
            } else {
                Ok(ChatOutcome {
                    text: "done".into(),
                    tool_calls: vec![],
                })
            }
        };
        let exec = |conn: &str, tool: &str, _args: &serde_json::Value| -> Result<String, String> {
            Ok(format!("{conn}.{tool} output"))
        };
        let history = vec![
            ChatMessage::new("system", "sys".into()),
            ChatMessage::new("user", "list notes".into()),
        ];
        let res = run_loop(turn, exec, history, &specs, &map, &valid, true).unwrap();
        assert_eq!(res.answer, "done");
        assert_eq!(res.calls_made, vec!["cofi.kb_list".to_string()]);
        assert!(res.results[0].contains("output"));
        // second turn saw the tool result fed back
        assert!(seen.borrow().iter().any(|s| s.starts_with("tool:")));
    }

    #[test]
    fn preview_mode_executes_nothing() {
        let tools = sample_tools();
        let (specs, map) = build_tool_specs(&tools);
        let valid = vec![("cofi".to_string(), "kb_list".to_string())];
        let fn_name = specs[0].name.clone();
        let exec_calls = RefCell::new(0);
        let turn = |_h: &[ChatMessage], _s: &[ToolSpec]| -> Result<ChatOutcome, String> {
            Ok(ChatOutcome {
                text: String::new(),
                tool_calls: vec![ToolCallData {
                    id: "c1".into(),
                    name: fn_name.clone(),
                    arguments: serde_json::json!({}),
                }],
            })
        };
        let exec = |_c: &str, _t: &str, _a: &serde_json::Value| -> Result<String, String> {
            *exec_calls.borrow_mut() += 1;
            Ok("should not happen".into())
        };
        let res = run_loop(
            turn,
            exec,
            vec![ChatMessage::new("user", "x".into())],
            &specs,
            &map,
            &valid,
            false,
        )
        .unwrap();
        assert_eq!(*exec_calls.borrow(), 0);
        assert!(res.preview.unwrap().contains("kb_list"));
    }

    #[test]
    fn unknown_function_refused_and_first_turn_error_marked() {
        let tools = sample_tools();
        let (specs, map) = build_tool_specs(&tools);
        let valid = vec![("cofi".to_string(), "kb_list".to_string())];
        let turn = |_h: &[ChatMessage], _s: &[ToolSpec]| -> Result<ChatOutcome, String> {
            Ok(ChatOutcome {
                text: String::new(),
                tool_calls: vec![ToolCallData {
                    id: "c1".into(),
                    name: "evil__delete".into(),
                    arguments: serde_json::json!({}),
                }],
            })
        };
        let err = run_loop(
            turn,
            |_c, _t, _a| Ok("no".into()),
            vec![ChatMessage::new("user", "x".into())],
            &specs,
            &map,
            &valid,
            true,
        )
        .unwrap_err();
        assert!(err.contains("unknown function"), "{err}");

        let turn2 = |_h: &[ChatMessage], _s: &[ToolSpec]| -> Result<ChatOutcome, String> {
            Err("model does not support tools".into())
        };
        let err2 = run_loop(
            turn2,
            |_c, _t, _a| Ok("no".into()),
            vec![ChatMessage::new("user", "x".into())],
            &specs,
            &map,
            &valid,
            true,
        )
        .unwrap_err();
        assert!(err2.starts_with("native-failed:"), "{err2}");
    }
}
