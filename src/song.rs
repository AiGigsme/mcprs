//! Song flows for Suno: create in simple or custom mode, publish, show, edit.
use crate::{call_tool, find_bot, mcp};
use std::collections::HashMap;

pub fn read_value(v: &str) -> Result<String, String> {
    if let Some(path) = v.strip_prefix('@') {
        std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))
    } else {
        Ok(v.to_string())
    }
}

pub fn json_arg(raw: &str) -> Result<serde_json::Value, String> {
    let text = read_value(raw)?;
    serde_json::from_str(&text).map_err(|e| format!("bad json: {e}"))
}

pub fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

/// Suno simple mode takes `description` alone — a separate `style` param
/// mixed with it is a 400 (see the audio-create schema). So the GUI folds
/// the user's style/language words INTO the description text Suno's
/// simple-mode writer receives: "a love song about an older couple" +
/// "Colombian salsa, sung in Spanish" reaches Suno as one description
/// that carries topic, style, and language together.
pub fn simple_mode_description(description: &str, style: &str) -> String {
    let d = description.trim();
    let s = style.trim();
    if s.is_empty() {
        d.to_string()
    } else if d.is_empty() {
        format!("style: {s}")
    } else {
        format!("{d} — style: {s}")
    }
}

pub fn build_create_args(
    description: &str,
    lyrics: &str,
    style: &str,
    title: &str,
    instrumental: bool,
    key: &str,
) -> Result<serde_json::Value, String> {
    let mut obj = serde_json::Map::new();
    obj.insert(
        "idempotency_key".into(),
        serde_json::Value::String(key.to_string()),
    );
    if !description.is_empty() && (!lyrics.is_empty() || !style.is_empty() || !title.is_empty()) {
        return Err("Use one mode: --description alone (simple), or --lyrics with --style and --title (custom). Do not mix them.".into());
    }
    if !description.is_empty() {
        obj.insert(
            "description".into(),
            serde_json::Value::String(description.to_string()),
        );
    }
    if !lyrics.is_empty() {
        obj.insert(
            "lyrics".into(),
            serde_json::Value::String(lyrics.to_string()),
        );
    }
    if !style.is_empty() {
        obj.insert("style".into(), serde_json::Value::String(style.to_string()));
    }
    if !title.is_empty() {
        obj.insert("title".into(), serde_json::Value::String(title.to_string()));
    }
    if instrumental {
        obj.insert("instrumental".into(), serde_json::Value::Bool(true));
    }
    if obj.len() == 1 && !instrumental {
        return Err("Give --description, or --lyrics, or --instrumental.".into());
    }
    Ok(serde_json::Value::Object(obj))
}

pub fn clip_ids(result: &str) -> Vec<String> {
    // Tool results come back as JSON text; pull clip_ids or id out of it.
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(result) {
        if let Some(arr) = v.get("clip_ids").and_then(|a| a.as_array()) {
            return arr
                .iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect();
        }
        if let Some(id) = v.get("id").and_then(|a| a.as_str()) {
            return vec![id.to_string()];
        }
    }
    Vec::new()
}

pub fn song_command(args: &[String]) -> Result<String, String> {
    // song <bot> create|publish|show|edit ...
    let bot_name = args
        .get(1)
        .ok_or("use: song <bot> create|publish|show|edit")?
        .clone();
    let action = args.get(2).map(|s| s.as_str()).unwrap_or("");
    let bot = find_bot(&bot_name)?;
    let conn = if bot.connections.iter().any(|c| c.name == "suno") {
        "suno"
    } else {
        return Err(
            "this bot has no suno connection. Run: connect add-suno <bot> then login.".into(),
        );
    };
    match action {
        "create" => {
            let description = flag_value(args, "--description")
                .map(|v| read_value(&v))
                .transpose()?
                .unwrap_or_default();
            let lyrics = flag_value(args, "--lyrics")
                .map(|v| read_value(&v))
                .transpose()?
                .unwrap_or_default();
            let style = flag_value(args, "--style").unwrap_or_default();
            let title = flag_value(args, "--title").unwrap_or_default();
            let instrumental = args.iter().any(|x| x == "--instrumental");
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let key = format!("gcb-{secs}-{}", std::process::id());
            let create_args =
                build_create_args(&description, &lyrics, &style, &title, instrumental, &key)?;
            let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
            let made = call_tool(&bot, conn, "audio-create", &create_args, held.get_mut(conn))?;
            let ids = clip_ids(&made);
            let mut out = format!("Created:\n{made}");
            if args.iter().any(|x| x == "--wait" || x == "--publish") && !ids.is_empty() {
                let wait_args = serde_json::json!({"ids": ids, "until": "complete"});
                let waited = call_tool(&bot, conn, "audio-wait", &wait_args, held.get_mut(conn))?;
                out.push_str(&format!("\nFinished:\n{waited}"));
            }
            if args.iter().any(|x| x == "--publish") {
                for id in &ids {
                    let pub_args = serde_json::json!({"id": id, "visibility": "public"});
                    match call_tool(&bot, conn, "audio-settings", &pub_args, held.get_mut(conn)) {
                        Ok(r) => out.push_str(&format!("\nPublished {id}: {r}")),
                        Err(e) => out.push_str(&format!("\nPublish {id} failed: {e}")),
                    }
                }
            }
            Ok(out)
        }
        "publish" => {
            let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
            let mut out = Vec::new();
            for id in &args[3..] {
                if id.starts_with("--") {
                    continue;
                }
                let pub_args = serde_json::json!({"id": id, "visibility": if args.iter().any(|x| x == "--private") { "private" } else { "public" }, "can_remix": args.iter().any(|x| x == "--remix")});
                match call_tool(&bot, conn, "audio-settings", &pub_args, held.get_mut(conn)) {
                    Ok(r) => out.push(format!("{id}: {r}")),
                    Err(e) => out.push(format!("{id}: FAILED {e}")),
                }
            }
            if out.is_empty() {
                return Err(
                    "use: song <bot> publish <song-id> [more ids] [--remix] [--private]".into(),
                );
            }
            Ok(out.join("\n"))
        }
        "show" => {
            let id = args.get(3).ok_or("use: song <bot> show <song-id>")?;
            let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
            call_tool(
                &bot,
                conn,
                "audio-retrieve",
                &serde_json::json!({"id": id}),
                held.get_mut(conn),
            )
        }
        "edit" => {
            let id = args.get(3).ok_or(
                "use: song <bot> edit <song-id> [--title T] [--lyrics @file] [--caption C]",
            )?;
            let mut obj = serde_json::Map::new();
            obj.insert("id".into(), serde_json::Value::String(id.clone()));
            if let Some(v) = flag_value(args, "--title") {
                obj.insert("title".into(), serde_json::Value::String(v));
            }
            if let Some(v) = flag_value(args, "--lyrics") {
                obj.insert("lyrics".into(), serde_json::Value::String(read_value(&v)?));
            }
            if let Some(v) = flag_value(args, "--caption") {
                obj.insert("caption".into(), serde_json::Value::String(v));
            }
            if obj.len() == 1 {
                return Err("nothing to edit. Give --title, --lyrics or --caption.".into());
            }
            let mut held: HashMap<String, mcp::StdioConn> = HashMap::new();
            call_tool(
                &bot,
                conn,
                "audio-edit",
                &serde_json::Value::Object(obj),
                held.get_mut(conn),
            )
        }
        _ => Err("use: song <bot> create|publish|show|edit. See README for examples.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_mode_folds_style_into_description() {
        assert_eq!(simple_mode_description("a love song", ""), "a love song");
        assert_eq!(
            simple_mode_description("  a love song  ", " salsa "),
            "a love song — style: salsa"
        );
        assert_eq!(simple_mode_description("", "salsa"), "style: salsa");
        // The folded text must survive build_create_args as description
        // ONLY (no style key Suno would 400 on in simple mode).
        let folded = simple_mode_description(
            "a love song about an older couple",
            "Colombian salsa, sung in Spanish",
        );
        let args = build_create_args(&folded, "", "", "", false, "k").unwrap();
        assert_eq!(
            args.get("description").and_then(|v| v.as_str()),
            Some("a love song about an older couple — style: Colombian salsa, sung in Spanish")
        );
        assert!(
            args.get("style").is_none(),
            "simple mode must not send a style param"
        );
    }
}
