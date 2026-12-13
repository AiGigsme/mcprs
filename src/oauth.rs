//! OAuth 2.1 login for remote MCP servers (Suno, Replit): discovery, dynamic
//! client registration, PKCE, a local callback, and a held token with refresh.
//! Token values are never printed. They are saved in oauth.json (mode 0600).
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Tokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_at: u64,
    #[serde(default)]
    pub token_endpoint: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub resource: String,
    /// Env var *name* holding the client secret for confidential
    /// clients (e.g. Google). The secret value itself is never stored.
    #[serde(default)]
    pub client_secret_env: String,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn rand_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    #[cfg(windows)]
    {
        // BCryptGenRandom with BCRYPT_USE_SYSTEM_PREFERRED_RNG (0x2):
        // the Windows CSPRNG, no extra crates. /dev/urandom doesn't
        // exist there, so the time-based fallback must never be the
        // primary path on Windows (PKCE verifiers/state live here).
        extern "system" {
            fn BCryptGenRandom(
                h_algorithm: *mut core::ffi::c_void,
                pb_buffer: *mut u8,
                cb_buffer: u32,
                dw_flags: u32,
            ) -> i32;
        }
        let ok =
            unsafe { BCryptGenRandom(std::ptr::null_mut(), buf.as_mut_ptr(), n as u32, 0x2) == 0 };
        if ok {
            return buf;
        }
    }
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    } else {
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (now_secs() >> (i % 8) & 0xff) as u8;
        }
    }
    buf
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn pkce_pair() -> (String, String) {
    let verifier = b64(&rand_bytes(32));
    let challenge = b64(&Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

#[cfg(target_os = "macos")]
fn keychain_enabled() -> bool {
    std::env::var("GROK_BOT_NO_KEYCHAIN")
        .map(|v| v != "1")
        .unwrap_or(true)
}
#[cfg(not(target_os = "macos"))]
fn keychain_enabled() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn keychain_set(key: &str, text: &str) -> bool {
    std::process::Command::new("security")
        .args([
            "add-generic-password",
            "-a",
            key,
            "-s",
            "grok-connect-bot",
            "-w",
            text,
            "-U",
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}
#[cfg(not(target_os = "macos"))]
fn keychain_set(_key: &str, _text: &str) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn keychain_get(key: &str) -> Option<String> {
    let out = std::process::Command::new("security")
        .args([
            "find-generic-password",
            "-a",
            key,
            "-s",
            "grok-connect-bot",
            "-w",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}
#[cfg(not(target_os = "macos"))]
fn keychain_get(_key: &str) -> Option<String> {
    None
}

#[allow(clippy::ptr_arg)]
fn store_path(home: &PathBuf) -> PathBuf {
    home.join("oauth.json")
}

#[allow(clippy::ptr_arg)]
pub fn load_all(home: &PathBuf) -> HashMap<String, Tokens> {
    let mut map: HashMap<String, Tokens> = std::fs::read_to_string(store_path(home))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    // Keychain wins when present; the file stays as a migration fallback.
    let index: Vec<String> = std::fs::read_to_string(home.join("oauth_index.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let mut keys: Vec<String> = map.keys().cloned().collect();
    for k in index {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    if keychain_enabled() {
        for k in keys {
            if let Some(text) = keychain_get(&k) {
                if let Ok(tokens) = serde_json::from_str::<Tokens>(&text) {
                    map.insert(k, tokens);
                }
            }
        }
    }
    map
}

#[allow(clippy::ptr_arg)]
pub fn save_all(home: &PathBuf, map: &HashMap<String, Tokens>) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| format!("{e}"))?;
    let path = store_path(home);
    // Preferred home is the Mac Keychain; the file keeps only an index plus
    // a fallback copy when the Keychain is unavailable.
    let mut in_keychain = 0usize;
    if keychain_enabled() {
        for (k, v) in map.iter() {
            if let Ok(text) = serde_json::to_string(v) {
                if keychain_set(k, &text) {
                    in_keychain += 1;
                }
            }
        }
    }
    let keys: Vec<String> = map.keys().cloned().collect();
    let _ = std::fs::write(
        home.join("oauth_index.json"),
        serde_json::to_string(&keys).unwrap_or_default(),
    );
    let text = if in_keychain == map.len() && !map.is_empty() {
        "{}".to_string()
    } else {
        serde_json::to_string(map).map_err(|e| format!("{e}"))?
    };
    std::fs::write(&path, text).map_err(|e| format!("{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn key(bot: &str, conn: &str) -> String {
    format!("{bot}/{conn}")
}

/// Steps 1-3 of discovery: MCP URL -> resource metadata -> auth server metadata.
pub fn discover(mcp_url: &str) -> Result<(String, String, Option<String>, String), String> {
    // Ask the MCP server; a 401 points at its resource metadata.
    let resp = ureq::post(mcp_url)
        .set("Accept", "application/json, text/event-stream")
        .send_json(serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}));
    let mut resource_meta: Option<String> = None;
    if let Err(ureq::Error::Status(_, r)) = &resp {
        if let Some(h) = r.header("WWW-Authenticate") {
            for part in h.split(',') {
                let part = part.trim().trim_start_matches("Bearer").trim();
                if let Some(v) = part.strip_prefix("resource_metadata=") {
                    resource_meta = Some(v.trim_matches('"').to_string());
                }
            }
        }
    }
    let resource_meta = resource_meta.unwrap_or_else(|| {
        // Well-known path = /.well-known/oauth-protected-resource + the MCP path.
        let after = mcp_url.split("://").nth(1).unwrap_or(mcp_url);
        let (host, path) = match after.split_once('/') {
            Some((h, p)) => (h, format!("/{p}")),
            None => (after, String::new()),
        };
        let scheme = mcp_url.split("://").next().unwrap_or("https");
        format!("{scheme}://{host}/.well-known/oauth-protected-resource{path}")
    });
    let meta: serde_json::Value = ureq::get(&resource_meta)
        .call()
        .map_err(|e| format!("resource metadata failed: {e}"))?
        .into_json()
        .map_err(|e| format!("{e}"))?;
    let auth_server = meta
        .get("authorization_servers")
        .and_then(|a| a.as_array())
        .and_then(|a| a.first())
        .and_then(|a| a.as_str())
        .ok_or("no authorization_servers in resource metadata")?
        .to_string();
    let base = auth_server.trim_end_matches('/');
    let as_meta: serde_json::Value =
        ureq::get(&format!("{base}/.well-known/oauth-authorization-server"))
            .call()
            .map_err(|e| format!("auth server metadata failed: {e}"))?
            .into_json()
            .map_err(|e| format!("{e}"))?;
    let auth_ep = as_meta
        .get("authorization_endpoint")
        .and_then(|v| v.as_str())
        .ok_or("no authorization_endpoint")?
        .to_string();
    let token_ep = as_meta
        .get("token_endpoint")
        .and_then(|v| v.as_str())
        .ok_or("no token_endpoint")?
        .to_string();
    let reg_ep = as_meta
        .get("registration_endpoint")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    // Scopes come from the protected-resource metadata. Without them the
    // resource server rejects the token as invalid_token.
    let scopes = scopes_from_meta(&meta);
    Ok((format!("{auth_ep}|{token_ep}"), auth_ep, reg_ep, scopes))
}

pub fn scopes_from_meta(meta: &serde_json::Value) -> String {
    let s = meta
        .get("scopes_supported")
        .and_then(|s| s.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    // No Suno-specific fallback here: generic sites must not inherit
    // another service's scopes. Presets that need Suno scopes rely on
    // Suno's protected-resource metadata, which lists them.
    s.trim().to_string()
}

pub fn register_client(reg_ep: &str, redirect: &str, scope: &str) -> Result<String, String> {
    let v: serde_json::Value = ureq::post(reg_ep)
        .send_json(serde_json::json!({
            "client_name": "grok-connect-bot",
            "redirect_uris": [redirect],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
            "scope": scope
        }))
        .map_err(|e| format!("client registration failed: {e}"))?
        .into_json()
        .map_err(|e| format!("{e}"))?;
    v.get("client_id")
        .and_then(|c| c.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("registration gave no client_id: {v}"))
}

pub fn resolve_secret(env_name: &str) -> Option<String> {
    if env_name.trim().is_empty() {
        return None;
    }
    std::env::var(env_name.trim())
        .ok()
        .filter(|v| !v.trim().is_empty())
}

fn build_token_body(form: &[(&str, &str)], secret: Option<&str>) -> String {
    let mut pairs: Vec<(String, String)> = form
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    if let Some(s) = secret.filter(|s| !s.trim().is_empty()) {
        pairs.push(("client_secret".into(), s.to_string()));
    }
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", k, url_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn post_token_with_secret(
    token_ep: &str,
    form: &[(&str, &str)],
    secret: Option<&str>,
) -> Result<Tokens, String> {
    let body = build_token_body(form, secret);
    let v: serde_json::Value = ureq::post(token_ep)
        .set("Content-Type", "application/x-www-form-urlencoded")
        .send_string(&body)
        .map_err(|e| format!("token request failed: {e}"))?
        .into_json()
        .map_err(|e| format!("{e}"))?;
    let access = v
        .get("access_token")
        .and_then(|a| a.as_str())
        .ok_or_else(|| format!("no access_token in reply: {v}"))?
        .to_string();
    Ok(Tokens {
        access_token: access,
        refresh_token: v
            .get("refresh_token")
            .and_then(|a| a.as_str())
            .map(|s| s.to_string()),
        expires_at: now_secs() + v.get("expires_in").and_then(|a| a.as_u64()).unwrap_or(3600),
        token_endpoint: token_ep.to_string(),
        client_id: String::new(),
        resource: String::new(),
        client_secret_env: String::new(),
    })
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Is this bot/conn token actually in the macOS Keychain right now?
pub fn stored_in_keychain(home: &PathBuf, bot: &str, conn: &str) -> bool {
    if !keychain_enabled() {
        return false;
    }
    let k = key(bot, conn);
    if keychain_get(&k).is_some() {
        return true;
    }
    // Index exists and file holds no copy for this key.
    let _ = home;
    false
}

/// Human status for doctor/GUI: where the token really lives.
pub fn storage_status(home: &PathBuf, bot: &str, conn: &str) -> String {
    let all = load_all(home);
    if !all.contains_key(&key(bot, conn)) {
        return "none held".to_string();
    }
    if stored_in_keychain(home, bot, conn) {
        "Keychain".to_string()
    } else if std::env::var("GROK_BOT_NO_KEYCHAIN")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        "file fallback (0600, keychain disabled by env)".to_string()
    } else {
        "file fallback (0600) — Keychain unavailable; fix in doctor".to_string()
    }
}

/// Open a URL with the platform browser opener (macOS `open`, Linux
/// `xdg-open`, Windows `start`). Best-effort: the URL above is always
/// printed as the fallback.
pub fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(url)
        .spawn();
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let r: Result<std::process::Child, std::io::Error> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "no browser opener on this platform",
    ));
    let _ = r;
}

fn secret_env_string(env_name: Option<&str>) -> String {
    env_name.map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Full login with an optional confidential-client secret supplied via
/// env var *name* (e.g. Google OAuth clients: --client-id +
/// --client-secret-env). The secret value is read at token-exchange
/// time and never persisted.
#[allow(clippy::ptr_arg)]
pub fn login_full(
    home: &PathBuf,
    bot: &str,
    conn: &str,
    mcp_url: &str,
    client_id: Option<&str>,
    client_secret_env: Option<&str>,
) -> Result<String, String> {
    let (endpoints, _, reg_ep, scopes) = discover(mcp_url)?;
    let (auth_ep, token_ep) = endpoints.split_once('|').ok_or("bad endpoints")?;
    let listener =
        TcpListener::bind("127.0.0.1:0").map_err(|e| format!("cannot open local callback: {e}"))?;
    let port = listener.local_addr().map_err(|e| format!("{e}"))?.port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let client_id = match client_id {
        Some(id) if !id.trim().is_empty() => id.trim().to_string(),
        _ => match &reg_ep {
            Some(ep) => register_client(ep, &redirect, &scopes)?,
            None => return Err("this server gives no dynamic registration, so it needs a client_id from the service. Set it with: login <bot> <conn> --client-id ID".into()),
        },
    };
    let (verifier, challenge) = pkce_pair();
    let state = b64(&rand_bytes(16));
    let auth_url = format!("{}?response_type=code&client_id={}&redirect_uri={}&state={}&code_challenge={}&code_challenge_method=S256&resource={}&scope={}",
        auth_ep, url_encode(&client_id), url_encode(&redirect), url_encode(&state), url_encode(&challenge), url_encode(mcp_url), url_encode(&scopes));
    println!("Open this page in your browser, sign in, and approve:\n{auth_url}");
    open_browser(&auth_url);
    // Wait for one callback hit (5 minute deadline, not forever).
    listener.set_nonblocking(true).map_err(|e| format!("{e}"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let (mut stream, _) = loop {
        match listener.accept() {
            Ok(pair) => break pair,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() > deadline {
                    return Err("login timed out after 5 minutes waiting for the browser callback. Re-run login.".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => return Err(format!("callback failed: {e}")),
        }
    };
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| format!("{e}"))?);
    let mut first = String::new();
    reader.read_line(&mut first).map_err(|e| format!("{e}"))?;
    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\nDone. You can close this tab and return to the terminal.");
    let query = first
        .split_whitespace()
        .nth(1)
        .and_then(|p| p.split('?').nth(1))
        .unwrap_or("");
    let mut code = String::new();
    let mut got_state = String::new();
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = v.to_string(),
                "state" => got_state = v.to_string(),
                _ => {}
            }
        }
    }
    if got_state != state {
        return Err("state mismatch in callback, login stopped".into());
    }
    if code.is_empty() {
        return Err(format!("no code in callback: {first}"));
    }
    let secret = client_secret_env.and_then(resolve_secret);
    let mut tokens = post_token_with_secret(
        token_ep,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("client_id", &client_id),
            ("code_verifier", &verifier),
            ("resource", mcp_url),
        ],
        secret.as_deref(),
    )?;
    tokens.client_secret_env = secret_env_string(client_secret_env);
    tokens.client_id = client_id;
    tokens.resource = mcp_url.to_string();
    let mut all = load_all(home);
    all.insert(key(bot, conn), tokens);
    save_all(home, &all)?;
    Ok(format!("Login held for {bot}/{conn}. Token stored: {}. Never printed. It will refresh on its own in serve and daemon.", storage_status(home, bot, conn)))
}

#[allow(clippy::ptr_arg)]
pub fn force_refresh(home: &PathBuf, bot: &str, conn: &str) -> Result<Option<String>, String> {
    let mut all = load_all(home);
    let k = key(bot, conn);
    let Some(t) = all.get(&k).cloned() else {
        return Ok(None);
    };
    let Some(refresh) = &t.refresh_token else {
        return Ok(None);
    };
    let secret = resolve_secret(&t.client_secret_env);
    let mut next = post_token_with_secret(
        &t.token_endpoint,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", &t.client_id),
            ("resource", &t.resource),
        ],
        secret.as_deref(),
    )?;
    next.client_id = t.client_id.clone();
    next.resource = t.resource.clone();
    next.client_secret_env = t.client_secret_env.clone();
    if next.refresh_token.is_none() {
        next.refresh_token = t.refresh_token.clone();
    }
    let access = next.access_token.clone();
    all.insert(k, next);
    save_all(home, &all)?;
    Ok(Some(access))
}

/// Safe summary of the held token: type, scopes, audience, expiry. Never the value.
#[allow(clippy::ptr_arg)]
pub fn token_info(home: &PathBuf, bot: &str, conn: &str) -> String {
    let all = load_all(home);
    let Some(t) = all.get(&key(bot, conn)) else {
        return "token: none held. Run login first.".into();
    };
    let kind = if t.access_token.split('.').count() == 3 {
        "JWT"
    } else {
        "opaque"
    };
    let mut scope = String::new();
    let mut aud = String::new();
    if kind == "JWT" {
        if let Some(payload) = t.access_token.split('.').nth(1) {
            let mut s = payload.to_string();
            while s.len() % 4 != 0 {
                s.push('=');
            }
            let s = s.trim_end_matches('=');
            if let Ok(bytes) = URL_SAFE_NO_PAD.decode(s) {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    scope = v
                        .get("scope")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    aud = v.get("aud").map(|x| x.to_string()).unwrap_or_default();
                }
            }
        }
    }
    let left = t.expires_at as i64 - now_secs() as i64;
    format!(
        "token: {kind}, expires in {left}s, refresh held: {}, scope: {}, aud: {}",
        t.refresh_token.is_some(),
        if scope.is_empty() {
            "(unknown)"
        } else {
            &scope
        },
        if aud.is_empty() {
            "(unknown)".into()
        } else {
            aud
        }
    )
}

#[allow(clippy::ptr_arg)]
pub fn fresh_token(home: &PathBuf, bot: &str, conn: &str) -> Result<Option<String>, String> {
    let mut all = load_all(home);
    let k = key(bot, conn);
    let Some(t) = all.get(&k).cloned() else {
        return Ok(None);
    };
    if t.expires_at > now_secs() + 180 {
        return Ok(Some(t.access_token));
    }
    let Some(refresh) = &t.refresh_token else {
        return Ok(Some(t.access_token));
    };
    let secret = resolve_secret(&t.client_secret_env);
    let mut next = post_token_with_secret(
        &t.token_endpoint,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", &t.client_id),
            ("resource", &t.resource),
        ],
        secret.as_deref(),
    )?;
    next.client_id = t.client_id.clone();
    next.resource = t.resource.clone();
    next.client_secret_env = t.client_secret_env.clone();
    if next.refresh_token.is_none() {
        next.refresh_token = t.refresh_token.clone();
    }
    let access = next.access_token.clone();
    all.insert(k, next);
    save_all(home, &all)?;
    Ok(Some(access))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn token_body_includes_secret_only_when_present() {
        let form = [("grant_type", "refresh_token"), ("client_id", "abc")];
        assert_eq!(
            build_token_body(&form, None),
            "grant_type=refresh_token&client_id=abc"
        );
        assert_eq!(
            build_token_body(&form, Some("s3cr3t")),
            "grant_type=refresh_token&client_id=abc&client_secret=s3cr3t"
        );
        assert!(!build_token_body(&form, Some("  ")).contains("client_secret"));
    }

    #[test]
    fn scopes_come_from_resource_metadata() {
        let meta =
            serde_json::json!({"scopes_supported":["api:v0","credits:spend","offline_access"]});
        assert_eq!(
            scopes_from_meta(&meta),
            "api:v0 credits:spend offline_access"
        );
        assert_eq!(scopes_from_meta(&serde_json::json!({})), "");
    }
}
