//! Shared tool-schema helpers salvaged from the legacy TUI (removed in
//! 1.0): schema-driven form properties, typed value parsing, and Suno
//! library parsing. Used by the GUI Tools/Songs panels.
#[derive(Clone)]
pub struct GenProp {
    pub name: String,
    pub kind: String,
    pub required: bool,
    pub desc: String,
}

pub fn schema_props(tool: &serde_json::Value) -> Vec<GenProp> {
    let schema = tool
        .get("inputSchema")
        .cloned()
        .unwrap_or(serde_json::json!({}));
    let required: Vec<String> = schema
        .get("required")
        .and_then(|r| r.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    if let Some(props) = schema.get("properties").and_then(|p| p.as_object()) {
        for (name, def) in props {
            let kind = def
                .get("enum")
                .map(|_| "enum".to_string())
                .unwrap_or_else(|| {
                    def.get("type")
                        .and_then(|x| x.as_str())
                        .unwrap_or("string")
                        .to_string()
                });
            let desc = def
                .get("description")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .chars()
                .take(90)
                .collect();
            out.push(GenProp {
                required: required.contains(name),
                name: name.clone(),
                kind,
                desc,
            });
        }
    }
    out.sort_by_key(|p| !p.required);
    out
}

pub fn parse_typed_value(raw: &str, kind: &str) -> serde_json::Value {
    let raw = raw.trim();
    match kind {
        "integer" => raw
            .parse::<i64>()
            .map(serde_json::Value::from)
            .unwrap_or_else(|_| serde_json::Value::String(raw.to_string())),
        "number" => raw
            .parse::<f64>()
            .map(serde_json::Value::from)
            .unwrap_or_else(|_| serde_json::Value::String(raw.to_string())),
        "boolean" => serde_json::Value::Bool(matches!(
            raw.to_lowercase().as_str(),
            "y" | "yes" | "true" | "1"
        )),
        "array" => serde_json::from_str(raw).unwrap_or_else(|_| {
            serde_json::Value::Array(
                raw.split(',')
                    .map(|s| serde_json::Value::String(s.trim().to_string()))
                    .collect(),
            )
        }),
        "object" => serde_json::from_str(raw).unwrap_or(serde_json::json!({})),
        _ => serde_json::Value::String(raw.to_string()),
    }
}

#[derive(Clone)]
pub struct SongItem {
    pub id: String,
    pub title: String,
    pub status: String,
    pub audio_url: String,
}

/// Pull a playable URL out of a Suno tool result (library items use
/// `song_url`; retrieve responses may nest it or use audioUrl).
pub fn audio_url_from_value(v: &serde_json::Value) -> String {
    const KEYS: [&str; 6] = [
        "song_url",
        "audioUrl",
        "audio_url",
        "streamUrl",
        "stream_url",
        "url",
    ];
    for k in KEYS {
        if let Some(u) = v.get(k).and_then(|x| x.as_str()) {
            if u.starts_with("http") {
                return u.to_string();
            }
        }
    }
    for nested in ["clip", "item", "song", "data"] {
        if let Some(inner) = v.get(nested) {
            let u = audio_url_from_value(inner);
            if !u.is_empty() {
                return u;
            }
        }
    }
    if let Some(arr) = v.as_array() {
        for item in arr {
            let u = audio_url_from_value(item);
            if !u.is_empty() {
                return u;
            }
        }
    }
    String::new()
}

pub fn audio_url_from(text: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(v) => audio_url_from_value(&v),
        Err(_) => String::new(),
    }
}

pub fn parse_library(text: &str) -> Vec<SongItem> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let arr = v
        .as_array()
        .cloned()
        .or_else(|| v.get("items").and_then(|a| a.as_array()).cloned())
        .or_else(|| v.get("clips").and_then(|a| a.as_array()).cloned())
        .or_else(|| v.get("songs").and_then(|a| a.as_array()).cloned())
        .unwrap_or_default();
    arr.iter()
        .map(|it| SongItem {
            id: it
                .get("id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            title: it
                .get("title")
                .and_then(|x| x.as_str())
                .or_else(|| it.get("name").and_then(|x| x.as_str()))
                .unwrap_or("Untitled")
                .to_string(),
            status: it
                .get("status")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            audio_url: audio_url_from_value(it),
        })
        .filter(|s| !s.id.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generic_form_schema_works() {
        let tool = serde_json::json!({"name":"audio-create","inputSchema":{"type":"object","properties":{"title":{"type":"string","description":"Song title"},"count":{"type":"integer"},"loud":{"type":"boolean"}},"required":["title"]}});
        let props = schema_props(&tool);
        assert_eq!(props[0].name, "title");
        assert!(props[0].required);
        assert_eq!(parse_typed_value("3", "integer"), serde_json::json!(3));
        assert_eq!(parse_typed_value("yes", "boolean"), serde_json::json!(true));
        assert_eq!(
            parse_typed_value("a,b", "array"),
            serde_json::json!(["a", "b"])
        );
    }
    #[test]
    fn library_parse_works() {
        let text = "{\"items\":[{\"id\":\"a1\",\"title\":\"Robot Song\",\"status\":\"complete\",\"song_url\":\"https://example.com/a1.mp3\"},{\"id\":\"b2\",\"name\":\"Second\",\"status\":\"streaming\"}]}";
        let songs = parse_library(text);
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].title, "Robot Song");
        assert_eq!(songs[1].id, "b2");
        assert_eq!(songs[0].audio_url, "https://example.com/a1.mp3");
        assert!(parse_library("not json").is_empty());
    }
}
