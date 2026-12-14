//! Popular MCP presets: one click adds a connection with endpoint,
//! auth type, docs, and required env-var names prefilled. Tiers are
//! honest about what "click login" means per service:
//! - `one-click`: official hosted server, browser OAuth via MCPrs login
//! - `official-advanced`: official server, but needs your own OAuth client
//! - `community`: community stdio server (npx/uvx/node), env keys or the
//!   server's own sign-in flow
//!
//! Verified against vendor docs/repos on 2026-12-11; sources in
//! docs/PRESETS_AND_CALENDAR.md.
use crate::{bots, find_bot, save, Bot, Conn};

#[derive(Clone, Copy, PartialEq)]
pub enum PresetTier {
    OneClick,
    OfficialAdvanced,
    Community,
}

impl PresetTier {
    pub fn label(&self) -> &'static str {
        match self {
            PresetTier::OneClick => "official · one-click sign-in",
            PresetTier::OfficialAdvanced => "official · advanced setup",
            PresetTier::Community => "community server",
        }
    }
    pub fn color_hex(&self) -> &'static str {
        match self {
            PresetTier::OneClick => "#34D399",
            PresetTier::OfficialAdvanced => "#60A5FA",
            PresetTier::Community => "#FBBF24",
        }
    }
}

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub kind: &'static str, // http | stdio
    pub url: &'static str,
    pub command: &'static [&'static str],
    pub auth: &'static str, // oauth | token | none
    pub env_names: &'static [&'static str],
    pub docs_url: &'static str,
    pub tier: PresetTier,
    pub notes: &'static str,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "suno",
        name: "Suno",
        icon: "🎵",
        kind: "http",
        url: "https://api.suno.com/mcp",
        command: &[],
        auth: "oauth",
        env_names: &[],
        docs_url: "https://docs.suno.com",
        tier: PresetTier::OneClick,
        notes: "Official Suno MCP. Sign in with your Suno account; song creation spends credits.",
    },
    Preset {
        id: "replit",
        name: "Replit",
        icon: "🛠",
        kind: "http",
        url: "https://mcp.replit.com/server/mcp",
        command: &[],
        auth: "oauth",
        env_names: &[],
        docs_url: "https://docs.replit.com/platforms/mcp-server",
        tier: PresetTier::OneClick,
        notes: "Official Replit MCP. Sign in with your Replit account.",
    },
    Preset {
        id: "github",
        name: "GitHub",
        icon: "🐙",
        kind: "http",
        url: "https://api.githubcopilot.com/mcp/",
        command: &[],
        auth: "oauth",
        env_names: &[],
        docs_url: "https://docs.github.com/en/copilot/how-tos/copilot-in-your-ide/customize-copilot/extend-copilot-with-tools-and-context/set-up-the-github-mcp-server",
        tier: PresetTier::OneClick,
        notes: "GitHub's official remote MCP server. One-click OAuth, no PAT needed.",
    },
    Preset {
        id: "notion",
        name: "Notion",
        icon: "📓",
        kind: "http",
        url: "https://mcp.notion.com/mcp",
        command: &[],
        auth: "oauth",
        env_names: &[],
        docs_url: "https://developers.notion.com/guides/mcp/get-started-with-mcp",
        tier: PresetTier::OneClick,
        notes: "Notion's official hosted MCP (OAuth). Respects your workspace permissions.",
    },
    Preset {
        id: "figma",
        name: "Figma",
        icon: "🎨",
        kind: "http",
        url: "https://mcp.figma.com/mcp",
        command: &[],
        auth: "oauth",
        env_names: &[],
        docs_url: "https://developers.figma.com/docs/figma-mcp-server/remote-server-installation",
        tier: PresetTier::OneClick,
        notes: "Figma's official remote MCP (OAuth scope mcp:connect).",
    },
    Preset {
        id: "facebook",
        name: "Facebook (Meta Ads)",
        icon: "📘",
        kind: "http",
        url: "https://mcp.facebook.com/ads",
        command: &[],
        auth: "oauth",
        env_names: &[],
        docs_url: "https://developers.facebook.com/documentation/mcp",
        tier: PresetTier::OneClick,
        notes: "Meta's OFFICIAL MCP is Ads/DevTools/WhatsApp only — there is no official Facebook-Page posting MCP. For Page/IG posting use the meta-social community preset below.",
    },
    Preset {
        id: "meta-social",
        name: "Instagram / Facebook Pages",
        icon: "🖼",
        kind: "stdio",
        url: "",
        command: &["node", "/path/to/meta-mcp/index.js"],
        auth: "none",
        env_names: &["ACCOUNTS", "META_APP_ID", "META_APP_SECRET"],
        docs_url: "https://github.com/hello-emrah/meta-mcp",
        tier: PresetTier::Community,
        notes: "Community meta-mcp (Instagram/Threads/Facebook Pages). First: git clone the repo + npm install, then edit this command to its index.js path. Per-account env pattern: INSTAGRAM_<KEY>_TOKEN/USER_ID, FACEBOOK_<KEY>_TOKEN/PAGE_ID, THREADS_<KEY>_TOKEN/USER_ID with ACCOUNTS=<key>,<key>.",
    },
    Preset {
        id: "tiktok",
        name: "TikTok",
        icon: "🎵",
        kind: "http",
        url: "https://business-api.tiktok.com/open_mcp/tt-ads-mcp-organic-social",
        command: &[],
        auth: "oauth",
        env_names: &[],
        docs_url: "https://business-api.tiktok.com/portal/docs/tiktok-social-mcp-server/v1.3",
        tier: PresetTier::OneClick,
        notes: "TikTok for Business official Social MCP (30+ organic endpoints). Sign-in via TikTok for Business; an app/account with the right access may be required.",
    },
    Preset {
        id: "linkedin",
        name: "LinkedIn",
        icon: "💼",
        kind: "stdio",
        url: "",
        command: &["npx", "-y", "linkedin-mcp-server"],
        auth: "none",
        env_names: &["LINKEDIN_CLIENT_ID", "LINKEDIN_CLIENT_SECRET"],
        docs_url: "https://github.com/gacabartosz/linkedin-mcp-server",
        tier: PresetTier::Community,
        notes: "Community linkedin-mcp-server. First create a LinkedIn Developer app (products: Share on LinkedIn + Sign In OIDC; redirect http://localhost:8585/callback) and export LINKEDIN_CLIENT_ID/SECRET. After adding, call its linkedin_auth_start tool once to sign in. Posting tool: linkedin_post_create. Optional: GEMINI_API_KEY for AI images.",
    },
    Preset {
        id: "youtube",
        name: "YouTube",
        icon: "🎬",
        kind: "stdio",
        url: "",
        command: &["npx", "-y", "zubeid-youtube-mcp-server"],
        auth: "none",
        env_names: &["YOUTUBE_API_KEY"],
        docs_url: "https://github.com/ZubeidHendricks/youtube-mcp-server",
        tier: PresetTier::Community,
        notes: "Community YouTube MCP (no official Google MCP for creators). Needs a YouTube Data API key: export YOUTUBE_API_KEY (Google Cloud Console → YouTube Data API v3).",
    },
    Preset {
        id: "x",
        name: "X (Twitter)",
        icon: "🐦",
        kind: "stdio",
        url: "",
        command: &["uvx", "--from", "x-twitter-mcp", "x-twitter-mcp-server"],
        auth: "none",
        env_names: &[
            "TWITTER_API_KEY",
            "TWITTER_API_SECRET",
            "TWITTER_ACCESS_TOKEN",
            "TWITTER_ACCESS_TOKEN_SECRET",
            "TWITTER_BEARER_TOKEN",
        ],
        docs_url: "https://github.com/rafaljanicki/x-twitter-mcp-server",
        tier: PresetTier::Community,
        notes: "Community x-twitter-mcp (Python; needs uv, or: pip install x-twitter-mcp then command x-twitter-mcp-server). Needs X Developer Portal API keys+tokens exported. Posting tool: post_tweet.",
    },
    Preset {
        id: "spotify",
        name: "Spotify",
        icon: "🎧",
        kind: "stdio",
        url: "",
        command: &["npx", "-y", "@xavifabregat/spotify-mcp"],
        auth: "none",
        env_names: &[],
        docs_url: "https://github.com/XavierFabregat/spotify-mcp",
        tier: PresetTier::Community,
        notes: "Community Spotify MCP. The server runs its own Spotify OAuth flow on first use — follow its sign-in prompt from Ask/Tools.",
    },
    Preset {
        id: "google-calendar",
        name: "Google Calendar",
        icon: "📅",
        kind: "http",
        url: "https://calendarmcp.googleapis.com/mcp/v1",
        command: &[],
        auth: "oauth",
        env_names: &[],
        docs_url: "https://developers.google.com/workspace/calendar/api/guides/configure-mcp-server",
        tier: PresetTier::OfficialAdvanced,
        notes: "Google's OFFICIAL remote Calendar MCP — but it needs YOUR Google Cloud OAuth client (client ID + secret, 'Use this client for an AI-powered agent'); MCPrs now supports confidential clients: set Client id + Client secret env var on the connection (Edit), export the secret, then Sign in. For zero-auth calendar visibility use MCPrs' own .ics export (see docs/PRESETS_AND_CALENDAR.md). Community alternative: npx @cogell/gcal-mcp (own OAuth credentials file).",
    },
];

/// The obvious basic first move for a preset connection: (card title,
/// Ask prompt template; `{topic}`/`{focus}`/`{conn}` are filled from the
/// bot package). The wizard offers this per verified sub-bot so users
/// never have to guess what to do first with a fresh connection.
pub fn first_move(id: &str) -> Option<(&'static str, &'static str)> {
    FIRST_MOVES
        .iter()
        .find(|(pid, _, _)| *pid == id)
        .map(|(_, t, p)| (*t, *p))
}

const FIRST_MOVES: &[(&str, &str, &str)] = &[
    ("suno", "🎵 Create your first song", "Create a song about {topic}"),
    ("replit", "🛠 Try Replit", "List my Replit apps and suggest one small improvement for the newest one"),
    ("github", "🐙 Look at my GitHub", "List my recent GitHub repositories and open issues"),
    ("notion", "📓 Search my Notion", "Search my Notion workspace for {topic} and summarize the top hits"),
    ("figma", "🎨 Look at Figma", "List the Figma files and projects you can access"),
    ("facebook", "📘 Check my Meta Ads", "Summarize my Meta Ads account performance this week"),
    ("meta-social", "🖼 Draft a social post", "Draft a social post about {topic} for my pages, and show it to me before posting"),
    ("tiktok", "🖼 Check my TikTok", "Show my TikTok account and recent content performance"),
    ("linkedin", "💼 Make a LinkedIn post", "Draft a LinkedIn post about {topic} — today's focus: {focus}. Show it to me before posting."),
    ("youtube", "🎬 Check my YouTube", "Show my YouTube channel's recent videos and stats"),
    ("x", "🐦 Check my X", "Show my X profile and my recent posts"),
    ("spotify", "🎧 Play something", "Find music for {topic} and play it"),
    ("google-calendar", "📅 What's on", "What's on my calendar today and tomorrow?"),
];

pub fn find(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

pub fn to_conn(p: &Preset) -> Conn {
    Conn {
        name: p.id.to_string(),
        kind: p.kind.to_string(),
        command: p.command.iter().map(|s| s.to_string()).collect(),
        url: if p.url.is_empty() {
            None
        } else {
            Some(p.url.to_string())
        },
        token_env: None,
        auth: p.auth.to_string(),
        docs_url: if p.docs_url.is_empty() {
            None
        } else {
            Some(p.docs_url.to_string())
        },
        enabled: true,
        env_names: p.env_names.iter().map(|s| s.to_string()).collect(),
        client_id: String::new(),
        client_secret_env: String::new(),
        tool_cache: None,
    }
}

/// Add (or replace) a preset connection on a bot. Returns a summary.
pub fn add_preset(bot_name: &str, preset_id: &str) -> Result<String, String> {
    let preset = find(preset_id).ok_or_else(|| {
        format!(
            "unknown preset {preset_id}. Available: {}",
            PRESETS.iter().map(|p| p.id).collect::<Vec<_>>().join(", ")
        )
    })?;
    find_bot(bot_name)?;
    let mut list = bots();
    let b = list
        .iter_mut()
        .find(|b| b.name == bot_name)
        .ok_or_else(|| format!("no bot {bot_name}"))?;
    let existed = b.connections.iter().any(|c| c.name == preset.id);
    b.connections.retain(|c| c.name != preset.id);
    b.connections.push(to_conn(preset));
    save("bots.json", &list)?;
    let next = match preset.auth {
        "oauth" => format!("Next: mcprs login {bot_name} {} (browser sign-in), then: mcprs connect cache {bot_name} {}", preset.id, preset.id),
        _ if !preset.env_names.is_empty() => format!(
            "Next: export {} in your shell, then: mcprs connect cache {bot_name} {}",
            preset.env_names.join(" "),
            preset.id
        ),
        _ => format!("Next: mcprs connect cache {bot_name} {}", preset.id),
    };
    let existed_note = if existed { " (updated)" } else { "" };
    Ok(format!(
        "{} {} ({}){} added to bot {}.\nTier: {}.\n{}\n{next}",
        preset.icon,
        preset.name,
        preset.id,
        existed_note,
        bot_name,
        preset.tier.label(),
        preset.notes
    ))
}

pub fn apply_to_bot(bot: &mut Bot, preset: &Preset) {
    bot.connections.retain(|c| c.name != preset.id);
    bot.connections.push(to_conn(preset));
}

pub fn describe(p: &Preset) -> String {
    let endpoint = if p.kind == "http" {
        p.url.to_string()
    } else {
        p.command.join(" ")
    };
    format!(
        "{} {} ({}) — {} — {}",
        p.icon,
        p.name,
        p.id,
        p.tier.label(),
        endpoint
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_wellformed() {
        assert!(PRESETS.len() >= 10);
        for p in PRESETS {
            assert!(!p.id.is_empty() && !p.name.is_empty() && !p.icon.is_empty());
            if p.kind == "http" {
                assert!(p.url.starts_with("https://"), "{} url", p.id);
                assert!(p.command.is_empty(), "{} http has command", p.id);
            } else if p.kind == "stdio" {
                assert!(!p.command.is_empty(), "{} stdio needs command", p.id);
            } else {
                panic!("{} bad kind {}", p.id, p.kind);
            }
            assert!(
                matches!(p.auth, "oauth" | "token" | "none"),
                "{} auth",
                p.id
            );
        }
        // Legacy ids relied on by CLI/tests keep working.
        assert_eq!(find("suno").unwrap().url, "https://api.suno.com/mcp");
        assert_eq!(find("suno").unwrap().auth, "oauth");
        assert_eq!(
            find("replit").unwrap().url,
            "https://mcp.replit.com/server/mcp"
        );
        // The named popular sites are present.
        for id in [
            "youtube", "linkedin", "tiktok", "facebook", "github", "notion",
        ] {
            assert!(find(id).is_some(), "missing preset {id}");
        }
    }

    #[test]
    fn conn_inherits_preset_fields() {
        let c = to_conn(find("linkedin").unwrap());
        assert_eq!(c.kind, "stdio");
        assert_eq!(c.command[0], "npx");
        assert!(c.env_names.contains(&"LINKEDIN_CLIENT_ID".to_string()));
        assert!(c.enabled);
        let g = to_conn(find("github").unwrap());
        assert_eq!(g.auth, "oauth");
        assert_eq!(g.url.as_deref(), Some("https://api.githubcopilot.com/mcp/"));
    }

    #[test]
    fn every_preset_has_a_first_move() {
        for p in PRESETS {
            let (title, prompt) =
                first_move(p.id).unwrap_or_else(|| panic!("no first move for {}", p.id));
            assert!(!title.is_empty() && !prompt.is_empty(), "{}", p.id);
        }
        assert!(first_move("suno").unwrap().0.contains("song"));
        assert!(first_move("linkedin").unwrap().1.contains("{topic}"));
        assert_eq!(first_move("no-such-preset"), None);
    }
}
