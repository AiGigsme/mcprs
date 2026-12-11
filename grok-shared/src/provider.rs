//! Provider layer shared by the Grok apps: Ollama catalog + chat, and
//! OpenAI-compatible chat (BYOK / Grok / any compatible endpoint).
//! API keys are read from the environment at call time and never persisted.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProviderKind {
    Ollama,
    OpenAiCompat,
}

impl ProviderKind {
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "openai" | "openai-compat" | "openai_compat" | "compat" | "grok" | "byok" => {
                ProviderKind::OpenAiCompat
            }
            _ => ProviderKind::Ollama,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            ProviderKind::Ollama => "ollama",
            ProviderKind::OpenAiCompat => "openai-compat",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    /// Ollama host (e.g. http://localhost:11434) for Ollama kind.
    pub host: String,
    /// Base URL (e.g. https://api.x.ai/v1) for OpenAI-compatible kind.
    pub base_url: String,
    pub model: String,
    /// Name of the env var holding the API key (value never stored here).
    pub api_key_env: String,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            kind: ProviderKind::Ollama,
            host: std::env::var("OLLAMA_HOST").unwrap_or_else(|_| "http://localhost:11434".into()),
            base_url: "https://api.openai.com/v1".into(),
            model: std::env::var("GROK_ASK_MODEL")
                .or_else(|_| std::env::var("OLLAMA_MODEL"))
                .unwrap_or_else(|_| "llama3:latest".into()),
            api_key_env: "OPENAI_API_KEY".into(),
        }
    }
}

impl ProviderConfig {
    pub fn describe(&self) -> String {
        match self.kind {
            ProviderKind::Ollama => format!("ollama {} model {}", self.host, self.model),
            ProviderKind::OpenAiCompat => format!(
                "openai-compat {} model {} (key from ${})",
                self.base_url, self.model, self.api_key_env
            ),
        }
    }
    fn api_key(&self) -> Option<String> {
        // Prefer the configured env name, then the usual fallbacks.
        for name in [
            &self.api_key_env,
            "OPENAI_API_KEY",
            "GROK_API_KEY",
            "XAI_API_KEY",
        ] {
            if let Ok(v) = std::env::var(name) {
                if !v.trim().is_empty() {
                    return Some(v);
                }
            }
        }
        None
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalModel {
    pub name: String,
    pub size_bytes: u64,
}

impl LocalModel {
    pub fn size_label(&self) -> String {
        if self.size_bytes >= 1_000_000_000 {
            format!("{:.1} GB", self.size_bytes as f64 / 1e9)
        } else if self.size_bytes >= 1_000_000 {
            format!("{:.0} MB", self.size_bytes as f64 / 1e6)
        } else {
            String::new()
        }
    }
    pub fn is_embedding(&self) -> bool {
        let n = self.name.to_lowercase();
        n.contains("embed")
            || n.contains("bge")
            || n.contains("minilm")
            || n.contains("nomic-embed")
    }
}

/// Parse an Ollama `/api/tags` payload into size-carrying models.
pub fn parse_model_tags(value: &serde_json::Value) -> Vec<LocalModel> {
    let mut out: Vec<LocalModel> = value
        .get("models")
        .and_then(|m| m.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|m| {
                    Some(LocalModel {
                        name: m.get("name")?.as_str()?.to_string(),
                        size_bytes: m.get("size").and_then(|s| s.as_u64()).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn fetch_ollama_models(host: &str) -> Result<Vec<LocalModel>, String> {
    let host = host.trim_end_matches('/');
    let v: serde_json::Value = ureq::get(&format!("{host}/api/tags"))
        .call()
        .map_err(|e| format!("cannot reach Ollama at {host}: {e}. Is it running? `ollama serve`"))?
        .into_json()
        .map_err(|e| format!("{e}"))?;
    Ok(parse_model_tags(&v))
}

/// Pick a chat-capable model: preferred wins if installed and not an
/// embedding model; never return an embedding model for chat.
pub fn pick_chat_model(models: &[LocalModel], preferred: &str) -> Option<String> {
    let usable = |n: &LocalModel| !n.is_embedding();
    if let Some(m) = models.iter().find(|m| m.name == preferred && usable(m)) {
        return Some(m.name.clone());
    }
    // Strip :latest for comparison (llama3 vs llama3:latest).
    let bare = preferred.split(':').next().unwrap_or(preferred);
    if let Some(m) = models
        .iter()
        .find(|m| usable(m) && (m.name == bare || m.name.starts_with(&format!("{bare}:"))))
    {
        return Some(m.name.clone());
    }
    // Preference order mirrors grok-cursor-bot's proven list.
    for pref in [
        "llama3:latest",
        "llama3.2",
        "qwen3:8b",
        "qwen2.5",
        "mistral",
        "gemma",
    ] {
        if let Some(m) = models.iter().find(|m| usable(m) && m.name.contains(pref)) {
            return Some(m.name.clone());
        }
    }
    models.iter().find(|m| usable(m)).map(|m| m.name.clone())
}

/// One non-streaming chat completion. `system` may be empty.
pub fn chat(cfg: &ProviderConfig, system: &str, user: &str) -> Result<String, String> {
    chat_messages(
        cfg,
        &[
            (
                if system.is_empty() { "user" } else { "system" },
                system.to_string(),
            ),
            ("user", user.to_string()),
        ]
        .into_iter()
        .filter(|(_, c)| !c.is_empty())
        .collect::<Vec<_>>(),
    )
}

pub fn chat_messages(cfg: &ProviderConfig, messages: &[(&str, String)]) -> Result<String, String> {
    let msgs: Vec<ChatMessage> = messages
        .iter()
        .map(|(r, c)| ChatMessage::new(r, c.clone()))
        .collect();
    Ok(chat_with_tools(cfg, &msgs, &[])?.text)
}

/// A function-tool specification for native tool calling.
#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

/// One function call requested by the model.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCallData {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

/// Conversation message, including tool-call/tool-result turns.
#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    pub tool_call_id: Option<String>,
    pub tool_calls: Vec<ToolCallData>,
}

impl ChatMessage {
    pub fn new(role: &str, content: String) -> Self {
        Self {
            role: role.to_string(),
            content,
            tool_call_id: None,
            tool_calls: vec![],
        }
    }
    pub fn tool_result(call_id: &str, content: String) -> Self {
        Self {
            role: "tool".to_string(),
            content,
            tool_call_id: Some(call_id.to_string()),
            tool_calls: vec![],
        }
    }
    pub fn assistant_calls(calls: Vec<ToolCallData>, text: String) -> Self {
        Self {
            role: "assistant".to_string(),
            content: text,
            tool_call_id: None,
            tool_calls: calls,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ChatOutcome {
    pub text: String,
    pub tool_calls: Vec<ToolCallData>,
}

fn args_value(v: Option<&serde_json::Value>) -> serde_json::Value {
    match v {
        Some(serde_json::Value::String(s)) => {
            serde_json::from_str(s).unwrap_or(serde_json::json!({}))
        }
        Some(other) => other.clone(),
        None => serde_json::json!({}),
    }
}

/// Parse an Ollama `/api/chat` reply (with or without tool calls).
pub fn parse_ollama_outcome(v: &serde_json::Value) -> ChatOutcome {
    let text = v
        .pointer("/message/content")
        .and_then(|c| c.as_str())
        .unwrap_or("")
        .to_string();
    let mut tool_calls = Vec::new();
    if let Some(arr) = v.pointer("/message/tool_calls").and_then(|t| t.as_array()) {
        for (i, tc) in arr.iter().enumerate() {
            let name = tc
                .pointer("/function/name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            tool_calls.push(ToolCallData {
                id: format!("ollama-{i}"),
                name,
                arguments: args_value(tc.pointer("/function/arguments")),
            });
        }
    }
    ChatOutcome { text, tool_calls }
}

/// Parse an OpenAI-compatible chat-completions reply.
pub fn parse_openai_outcome(v: &serde_json::Value) -> Result<ChatOutcome, String> {
    if let Some(err) = v.get("error") {
        return Err(format!("hosted chat error: {err}"));
    }
    let msg = v
        .pointer("/choices/0/message")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let text = msg
        .get("content")
        .and_then(|c| c.as_str())
        .unwrap_or("")
        .to_string();
    let mut tool_calls = Vec::new();
    if let Some(arr) = msg.get("tool_calls").and_then(|t| t.as_array()) {
        for tc in arr {
            let name = tc
                .pointer("/function/name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            tool_calls.push(ToolCallData {
                id: tc
                    .get("id")
                    .and_then(|i| i.as_str())
                    .unwrap_or("")
                    .to_string(),
                name,
                arguments: args_value(tc.pointer("/function/arguments")),
            });
        }
    }
    Ok(ChatOutcome { text, tool_calls })
}

fn tool_specs_json(tools: &[ToolSpec]) -> Vec<serde_json::Value> {
    tools
        .iter()
        .map(|t| {
            serde_json::json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.parameters}})
        })
        .collect()
}

/// Chat with optional native function/tool calling. Models that do not
/// support tools simply return text (callers fall back to JSON plans).
pub fn chat_with_tools(
    cfg: &ProviderConfig,
    messages: &[ChatMessage],
    tools: &[ToolSpec],
) -> Result<ChatOutcome, String> {
    match cfg.kind {
        ProviderKind::Ollama => {
            let host = cfg.host.trim_end_matches('/');
            let msgs: Vec<serde_json::Value> = messages
                .iter()
                .map(|m| {
                    let mut v = serde_json::json!({"role": m.role, "content": m.content});
                    if !m.tool_calls.is_empty() {
                        v["tool_calls"] = serde_json::Value::Array(
                            m.tool_calls
                                .iter()
                                .map(|tc| {
                                    serde_json::json!({"function": {"name": tc.name, "arguments": tc.arguments}})
                                })
                                .collect(),
                        );
                    }
                    v
                })
                .collect();
            let mut body =
                serde_json::json!({"model": cfg.model, "messages": msgs, "stream": false});
            if !tools.is_empty() {
                body["tools"] = serde_json::Value::Array(tool_specs_json(tools));
            }
            let v: serde_json::Value = ureq::post(&format!("{host}/api/chat"))
                .timeout(std::time::Duration::from_secs(300))
                .send_json(body)
                .map_err(|e| format!("ollama chat failed ({host}, model {}): {e}. Is Ollama running with that model?", cfg.model))?
                .into_json()
                .map_err(|e| format!("{e}"))?;
            Ok(parse_ollama_outcome(&v))
        }
        ProviderKind::OpenAiCompat => {
            let base = cfg.base_url.trim_end_matches('/');
            let key = cfg.api_key().ok_or_else(|| {
                format!(
                    "no API key found in ${}. Set it in your environment; it is never stored by the app.",
                    cfg.api_key_env
                )
            })?;
            let msgs: Vec<serde_json::Value> = messages
                .iter()
                .map(|m| {
                    let mut v = serde_json::json!({"role": m.role, "content": m.content});
                    if let Some(id) = &m.tool_call_id {
                        v["tool_call_id"] = serde_json::Value::String(id.clone());
                    }
                    if !m.tool_calls.is_empty() {
                        v["tool_calls"] = serde_json::Value::Array(
                            m.tool_calls
                                .iter()
                                .map(|tc| {
                                    serde_json::json!({"id": tc.id, "type": "function", "function": {"name": tc.name, "arguments": tc.arguments.to_string()}})
                                })
                                .collect(),
                        );
                    }
                    v
                })
                .collect();
            let mut body =
                serde_json::json!({"model": cfg.model, "messages": msgs, "stream": false});
            if !tools.is_empty() {
                body["tools"] = serde_json::Value::Array(tool_specs_json(tools));
            }
            let v: serde_json::Value = ureq::post(&format!("{base}/chat/completions"))
                .timeout(std::time::Duration::from_secs(300))
                .set("Authorization", &format!("Bearer {key}"))
                .send_json(body)
                .map_err(|e| format!("hosted chat failed ({base}, model {}): {e}", cfg.model))?
                .into_json()
                .map_err(|e| format!("{e}"))?;
            parse_openai_outcome(&v)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tags_and_picks_chat_not_embedding() {
        let v = serde_json::json!({"models":[
            {"name":"nomic-embed-text:latest","size":274_000_000_u64},
            {"name":"llama3:latest","size":4_700_000_000_u64},
            {"name":"qwen3:8b","size":5_200_000_000_u64}]});
        let models = parse_model_tags(&v);
        assert_eq!(models.len(), 3);
        let llama = models.iter().find(|m| m.name == "llama3:latest").unwrap();
        assert_eq!(llama.size_label(), "4.7 GB");
        assert_eq!(
            pick_chat_model(&models, "nomic-embed-text:latest").as_deref(),
            Some("llama3:latest")
        );
        assert_eq!(
            pick_chat_model(&models, "qwen3").as_deref(),
            Some("qwen3:8b")
        );
    }

    #[test]
    fn parses_native_tool_calls_both_shapes() {
        // Ollama: arguments as object under message.tool_calls[].function
        let ollama = serde_json::json!({"message": {"role": "assistant", "content": "", "tool_calls": [
            {"function": {"name": "cofi__kb_list", "arguments": {}}},
            {"function": {"name": "suno__audio_create", "arguments": {"description": "happy robot"}}}
        ]}});
        let out = parse_ollama_outcome(&ollama);
        assert_eq!(out.tool_calls.len(), 2);
        assert_eq!(out.tool_calls[1].name, "suno__audio_create");
        assert_eq!(out.tool_calls[1].arguments["description"], "happy robot");

        // OpenAI-compatible: arguments as a JSON string, ids present
        let openai = serde_json::json!({"choices": [{"message": {"role": "assistant", "content": null, "tool_calls": [
            {"id": "call_9", "type": "function", "function": {"name": "cofi__kb_search", "arguments": "{\"query\": \"marmalade\"}"}}
        ]}}]});
        let out = parse_openai_outcome(&openai).unwrap();
        assert_eq!(out.tool_calls.len(), 1);
        assert_eq!(out.tool_calls[0].id, "call_9");
        assert_eq!(out.tool_calls[0].arguments["query"], "marmalade");

        // Plain text replies parse to zero calls, text preserved.
        let plain = parse_ollama_outcome(&serde_json::json!({"message": {"content": "hello"}}));
        assert_eq!(plain.text, "hello");
        assert!(plain.tool_calls.is_empty());
    }

    #[test]
    fn kind_parse() {
        assert_eq!(ProviderKind::parse("grok"), ProviderKind::OpenAiCompat);
        assert_eq!(ProviderKind::parse("anything"), ProviderKind::Ollama);
    }
}
