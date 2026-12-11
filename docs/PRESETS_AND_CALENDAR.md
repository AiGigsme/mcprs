# Popular MCP presets + calendar — research & design notes

Date: 2026-12-11. Sources checked live (vendor docs / repo READMEs).
Tiers are honest about what "click login" actually means per service.

## Preset registry (`src/presets.rs`)

GUI: **Connections → Popular presets** (click to add) and the same
gallery in **Add a site** (click fills the wizard). CLI:
`mcprs connect presets` · `mcprs connect add-<id> <bot>`.

| Preset | Kind / endpoint | Auth reality | Tier |
|---|---|---|---|
| Suno | `https://api.suno.com/mcp` | Official, browser OAuth in MCPrs | one-click |
| Replit | `https://mcp.replit.com/server/mcp` | Official, browser OAuth | one-click |
| GitHub | `https://api.githubcopilot.com/mcp/` | Official remote, one-click OAuth (no PAT needed) | one-click |
| Notion | `https://mcp.notion.com/mcp` | Official hosted, OAuth | one-click |
| Figma | `https://mcp.figma.com/mcp` | Official remote, OAuth (scope `mcp:connect`) | one-click |
| Facebook (Meta Ads) | `https://mcp.facebook.com/ads` | **Meta's official MCPs are Ads / DevTools / WhatsApp only.** There is no official Facebook-Page posting MCP. | one-click (ads) |
| Instagram/FB Pages (meta-social) | stdio `node <meta-mcp>/index.js` after cloning hello-emrah/meta-mcp | Community. Per-account env pattern `INSTAGRAM_<KEY>_TOKEN`, `FACEBOOK_<KEY>_TOKEN/PAGE_ID`, `ACCOUNTS=…`; needs Meta dev app. Publishing takes public media URLs (Meta limit). | community |
| TikTok | `https://business-api.tiktok.com/open_mcp/tt-ads-mcp-organic-social` | TikTok for Business official Social MCP (30+ organic endpoints). Sign-in via TikTok for Business; organic posting scopes may need app approval. | one-click* |
| LinkedIn | stdio `npx -y linkedin-mcp-server` (gacabartosz) | Community. Needs your own LinkedIn Developer app (`LINKEDIN_CLIENT_ID/SECRET`, redirect `http://localhost:8585/callback`), then call the server's `linkedin_auth_start` tool once. Posting tool: **`linkedin_post_create`**. | community |
| YouTube | stdio `npx -y zubeid-youtube-mcp-server` | Community (no official creator MCP). Needs `YOUTUBE_API_KEY` (YouTube Data API v3). | community |
| X (Twitter) | stdio `uvx --from x-twitter-mcp x-twitter-mcp-server` | Community (Python). Needs 5 X Developer Portal credentials as env vars. Posting tool: `post_tweet`. API access is paid/metered on X's side. | community |
| Spotify | stdio `npx -y @xavifabregat/spotify-mcp` | Community. Server runs its own Spotify OAuth on first use. | community |
| Google Calendar | `https://calendarmcp.googleapis.com/mcp/v1` | Google's **official** remote MCP — but it requires *your own* Google Cloud OAuth client (ID+secret, "AI-powered agent" flag, exact redirect URIs). MCPrs login is public-client PKCE today, so treat as advanced/manual until confidential-client support lands. Community alt: `npx @cogell/gcal-mcp` (own OAuth credentials file). | official-advanced |

\* TikTok: endpoint and connector flow are official; account/app
entitlements decide whether posting tools appear.

**Fix applied with this research:** the Daily-post routine template
used a guessed `linkedin.create_post`; the real tool on the preset
server is `linkedin_post_create`. Dry-runs now also *fail loudly*
when a step's connection doesn't exist on the bot, or its tool isn't
in the connection's cached schema (previously a broken template
dry-ran green).

## Calendar: built-in manager vs MCP vs shared feed

Short answers:

- **Phones/desktops don't speak MCP.** iOS/Android/Windows calendar
  apps subscribe to iCalendar (`.ics` files or `webcal://` URLs) and
  CalDAV — never to an MCP server. "MCP straight to your phone
  calendar" isn't a thing; MCP is an agent↔tool protocol.
- **Google Calendar MCP is real but heavy**: official remote server,
  yet you must create a Google Cloud project + OAuth client
  (secret, agent flag, redirect URIs) — exactly the BS described.
  Fine as an optional preset; wrong as the default path.
- **Apple/iCloud has no MCP at all** (CalDAV + app-specific passwords
  only). Android/Windows native calendars sit on top of Google/
  Outlook/CalDAV accounts similarly.

What MCPrs does instead (shipped): **its own calendar model →
`.ics` export** (`mcprs calendar export <bot>` · GUI Overview
"⬇ Export .ics calendar"). Routines become recurring VEVENTs
(RRULE from interval/daily/weekly schedules; cron approximated as
daily with a note), recent runs become single events, UIDs stable
per routine/run. Import once anywhere:

- **iOS:** tap the `.ics` in Files/Mail → *Add All to Calendar*;
  or Settings → Mail → Accounts → Add Account → Other → *Add
  Subscribed Calendar* with a URL (that's the feed phase below).
- **Android:** Calendar app → ⚙ → Import (file), or Google Calendar
  web → Other calendars → *From URL* (Google polls those slowly —
  hours, not minutes).
- **Windows:** Outlook → File → Open & Export → Import iCalendar;
  Outlook.com/Thunderbird accept subscribed URLs similarly.

### Recommended build order (next steps, not built yet)

1. **LAN feed (next):** the always-on daemon serves the same `.ics`
   at `http://<mac-lan-ip>:<port>/mcprs/<bot>-<token>.ics`
   (per-bot unguessable token path, read-only). Subscribing gives
   near-live updates on iOS/Windows/Thunderbird; Android-via-Google
   still lags by Google's poll interval. One-way by design.
2. **In-app Calendar panel:** month/week view from the same model
   (routines + runs + next-run), which is the real "calendar
   manager" for automation — your existing Google/Apple calendars
   stay untouched.
3. **Two-way sync only if ever needed:** CalDAV server (e.g.
   Radicale) sidecar or Google Calendar MCP preset with
   confidential-client OAuth support. Deliberately last: it's the
   heavyweight auth/sync surface for marginal gain over (1)+(2).

Security note for (1): a LAN URL is a capability — anyone who gets
the link can read the calendar. Keep the token long/random, bind to
LAN only, and document that clearly in the toggle.
