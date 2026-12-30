# LinkedIn Reversed

Rust CLI and API library for LinkedIn, reverse-engineered from the Android app (`com.linkedin.android`). Provides programmatic access to LinkedIn's core features: profiles, messaging, feed, connections, search, and notifications.

This project is for personal and educational use only.

## Features

The CLI (`linkedin-cli`) exposes 45 subcommands across 11 domains:

| Command | Description |
|---------|-------------|
| **Auth** | |
| `auth login` | Authenticate with a `li_at` cookie (from browser or env var) |
| `auth status` | Check session validity (live API call or local-only) |
| `auth logout` | Clear stored session |
| **Profile** | |
| `profile me` | Fetch your own profile |
| `profile view <id>` | View a profile by public identifier (vanity URL slug) |
| `profile visit <id>` | Visit a profile (registers in "who viewed my profile") |
| `profile viewers` | Show who viewed your profile |
| `profile appearances` | Show how often your profile appeared: all appearances, search appearances, change over the period, and where you appeared |
| `profile audit` | Audit your profile for staleness and missing sections |
| `profile posts <id>` | List recent posts by a member (most-recent first); `--with-first-comment` also surfaces URLs from the post author's own first comment (LinkedIn's link-in-first-comment pattern), skipping posts that report zero comments. Caches the slug-to-URN lookup on disk |
| **Feed** | |
| `feed list` | List feed updates (paginated); filter with `--author` or `--keyword` |
| `feed read <n>` | Show full post details for item N from the last `feed list` |
| `feed view <urn>` | Display a post by activity URN; scans your top-50 feed first and falls back to LinkedIn's `highlightedFeed` finder for out-of-window posts |
| `feed comments <n>` | Show comments on post N from the last `feed list` |
| `feed view-comment <ref>` | Show one comment by comment URN or "Copy link to comment" URL |
| `feed replies <ref>` | Show replies to one comment, oldest first, including hidden ones (`--count`, default 10) |
| `feed react <urn>` | React to a post (LIKE, PRAISE, EMPATHY, etc.) |
| `feed unreact <urn>` | Remove a reaction from a post |
| `feed comment <urn> <text>` | Comment on a feed post |
| `feed my-posts` | List your own posts with engagement analytics |
| `feed reactions <urn>` | Show who reacted to a post (names, headlines, reaction types) |
| `feed stats` | Aggregate engagement across your recent posts: totals, per-post averages, and engagement rate (interactions ÷ views) |
| `feed post <text>` | Create a new text post (public or connections-only) |
| **Messages** | |
| `messages list` | List conversations from the primary or spam inbox (`--category primary\|spam`); `--count` (default 10) fetches as many pages as needed, `--before <epoch_ms>` to filter |
| `messages read <id>` | Read the newest messages in a conversation (`--count`, default 20; `--before <epoch_ms>` to filter) |
| `messages send <recipient> <text> [--also <recipient>]...` | Send a message to a connection (new conversation); repeat `--also` to start a group conversation |
| `messages reply <id> <text>` | Reply to an existing conversation thread (stays in-thread for InMail/recruiter threads too) |
| **Connections** | |
| `connections list` | List your connections (paginated); `--all` to fetch every one, `--keyword` to filter |
| `connections invite <id>` | Send a connection request with optional message |
| `connections invite-batch --from-file <path>` | Send invitations to multiple members from a list (file or stdin) |
| `connections invitations` | List pending received invitations |
| `connections sent` | List pending invitations you sent, with the ID `connections withdraw` takes |
| `connections accept <id>` | Accept a pending invitation |
| `connections withdraw <id>` | Withdraw a sent (pending) invitation |
| **Search** | |
| `search people <keywords>` | Search for people by keywords |
| `search jobs <keywords>` | Search for jobs by keywords |
| `search posts <keywords>` | Search for posts/content by keywords |
| `search react <n>` | React to a post from the last search results |
| `search view <n>` | View a profile from the last people search results |
| `search invite <n>` | Send a connection request to a profile from the last people search |
| **Company** | |
| `company view <slug>` | View company info by URL slug |
| `company followers <slug>` | List company page followers (requires admin access) |
| **Events** | |
| `events view <id>` | View event details by event ID |
| `events attendees <id>` | List event attendees (paginated) |
| **Notifications** | |
| `notifications list` | List notification cards (paginated) |
| `notifications mentions <n>` | Show everyone @-mentioned in the post behind notification N |
| **Composite** | |
| `inbox` | Daily inbox: unread messages, pending invitations, recent notifications |
| `who <company>` | Who do you know at a company? Network overlap in one command |
| **Shell** | |
| `completions <shell>` | Generate shell completions (bash, zsh, fish, powershell, elvish) |

Most list commands support `--count`, `--start` (or `--before` for cursor pagination), and `--json` for raw JSON output. `messages read <id>` walks the whole thread and shows the newest `--count` messages; `--before <epoch_ms>` limits it to messages delivered before that time. Write commands that reach other people (`feed react`, `feed comment`, `feed post`, `messages send`, `messages reply`, `search react`, `search invite`, `connections invite`, `connections invite-batch`, `connections accept`, `connections withdraw`) require `--yes` to confirm. Without it they refuse; the `search` and `connections` commands also say what they would do and to whom.

## Installation

### Prerequisites

This project uses Nix for reproducible builds. All dependencies (Rust toolchain, Android tools, analysis tools) are declared in `shell.nix`.

```bash
# Enter the development shell
nix-shell

# Build the workspace
just build

# Run all checks (build + test + lint + format)
just e2e
```

### Just Recipes

| Recipe | Description |
|--------|-------------|
| `just build` | Build the Rust workspace |
| `just test` | Run all tests |
| `just lint` | Run clippy (warnings are errors) |
| `just fmt` | Format all code |
| `just fmt-check` | Check formatting without modifying |
| `just e2e` | Full gate: build, test, lint, format check |
| `just run <args>` | Run the CLI with arguments |

## Authentication

LinkedIn API access requires a `li_at` session cookie. This is a cookie-based auth approach -- no OAuth app registration needed.

### Getting the li_at cookie

1. Log into linkedin.com in Chrome
2. Open DevTools: F12 (or Cmd+Option+I on macOS)
3. Go to **Application** tab > **Cookies** > `https://www.linkedin.com`
4. Find the `li_at` cookie and copy its value

### Logging in

```bash
# Pass directly
li auth login --li-at "AQEDAQx..."

# Or via environment variable
export LINKEDIN_LI_AT="AQEDAQx..."
li auth login

# Verify the session works (makes a live API call)
li auth status

# Check only the local session file, without an API call
li auth status --local
```

The session is stored in your platform's data directory:
`~/Library/Application Support/linkedin/session.json` on macOS,
`~/.local/share/linkedin/session.json` on Linux.

Two more files can sit next to it:

- `browser_cookies.json`: your full set of browser cookies, as a JSON object
  of name to value. When it exists, the CLI uses it instead of
  `session.json`. Set `LINKEDIN_COOKIES_FILE` to read it from another path.
  The CLI never looks for it in the current directory. Cookies with
  malformed names, or values containing `"` or control characters, are
  skipped.
- `profile_urns.json`: the slug-to-URN cache `profile posts` keeps, so a
  repeat run for the same member skips 1 to 4 lookup requests. An entry is
  dropped when its URN gets an HTTP 404. `messages send` and
  `connections invite` never use it, because a slug can change owners.
  Delete the file at any time to clear it.

### Routing through a proxy

Set a proxy URL to route API requests through an HTTP(S)/SOCKS proxy (useful for
inspecting traffic or egress control). The client checks `LINKEDIN_PROXY_URL`
first, then `HTTPS_PROXY`, then `HTTP_PROXY`; a blank value counts as unset.

```bash
LINKEDIN_PROXY_URL="http://127.0.0.1:8888" li messages list
```

Library callers can pass this explicitly instead of via the environment:

```rust
use linkedin_api::client::{ClientOptions, LinkedInClient};
let client = LinkedInClient::with_options(ClientOptions {
    proxy_url: Some("http://127.0.0.1:8888".into()),
})?;
```

## Usage

### Profile

```bash
# Your own profile
li profile me

# View someone's profile
li profile view john-doe-123

# Compact summary instead of the full ~150KB profile dump (good for scripting)
li profile view john-doe-123 --summary

# Visit a profile (shows up in "who viewed")
li profile visit john-doe-123

# Who viewed your profile
li profile viewers

# How often your profile appeared, and where (posts, comments, search, ...)
li profile appearances

# Audit your profile for staleness
li profile audit

# Recent posts by a member (curator-watch use case)
li profile posts john-doe-123 --count 20

# Include first-comment URLs. Useful when an author drops the article link
# in their post's first comment (a common workaround for LinkedIn's downrank
# on posts with external links in the body). Posts that report zero
# comments make no extra request.
li profile posts john-doe-123 --count 20 --with-first-comment --json
```

### Feed

```bash
# List recent feed items
li feed list --count 20

# Filter the feed by author or by keyword in the post text
# (both case-insensitive substring matches)
li feed list --count 40 --author "jane doe"
li feed list --count 40 --keyword "rust"

# Read full details of post #3 from the last feed list
li feed read 3

# View a specific post by URN (cache-warm in your top-50 feed,
# or via the highlightedFeed fallback for older posts)
li feed view urn:li:activity:7312345678901234567

# Show comments on post #5 from the last feed list
li feed comments 5

# Show one comment from its "Copy link to comment" URL (or its URN)
li feed view-comment 'https://www.linkedin.com/feed/update/urn:li:ugcPost:7312345678901234567?commentUrn=urn%3Ali%3Acomment%3A%28ugcPost%3A7312345678901234567%2C7312345678901234999%29'

# All replies to that comment, including the ones LinkedIn hides
li feed replies 'urn:li:fsd_comment:(7312345678901234999,urn:li:ugcPost:7312345678901234567)'

# Your own posts with engagement metrics
li feed my-posts --count 10

# Who reacted to a specific post — use --from-list N after `feed list` /
# `feed my-posts` so the CLI picks the right URN type (ugcPost vs activity;
# LinkedIn's reactions endpoint is picky depending on post backing)
li feed list --count 10
li feed reactions --from-list 3
# Passing a URN directly also works, but activity URNs silently return 0
# for ugcPost-backed posts — the CLI prints a hint when it sees that
li feed reactions urn:li:activity:7312345678901234567

# Aggregate stats across your recent posts
li feed stats

# Like a post
li feed react urn:li:activity:7312345678901234567 --yes

# Celebrate a post
li feed react urn:li:activity:7312345678901234567 --type CELEBRATION --yes

# Remove a reaction
li feed unreact urn:li:activity:7312345678901234567

# Comment on a post
li feed comment urn:li:activity:7312345678901234567 "Great post!" --yes

# Create a post
li feed post "Hello LinkedIn!" --yes
li feed post "Only for my network" --visibility CONNECTIONS_ONLY --yes
```

### Messages

```bash
# List conversations
li messages list --count 20

# List the spam / filtered inbox instead of the primary one
li messages list --category spam

# Read a conversation
li messages read 2-abc123

# Send a message (new conversation)
li messages send john-doe-123 "Hey, wanted to connect about..." --yes

# Reply to an existing conversation. The reply is pinned to the thread by
# conversation URN, so it stays in the same thread for InMail/recruiter
# threads as well as regular ones (rather than forking a new conversation).
li messages reply 2-abc123 "Thanks for getting back to me" --yes
```

### Connections

```bash
# List connections
li connections list --count 50

# Fetch every connection (auto-paginates with throttling), or filter by
# name/headline substring
li connections list --all
li connections list --keyword "product"

# Send a connection request
li connections invite john-doe-123 --yes
li connections invite john-doe-123 --message "Met you at the conference" --yes

# Batch invitations from a file (one public ID or fsd_profile URN per line;
# also accepts stdin via --from-file -)
li connections invite-batch --from-file invites.txt --message "Hi from the meetup" --yes
# Tune the throttle (default 2000ms between calls) or halt on the first failure
li connections invite-batch --from-file invites.txt --pacing-ms 3000 --stop-on-error --yes

# List pending received invitations
li connections invitations

# Accept an invitation (get ID and secret from invitations --json)
li connections accept 7312345678901234567 --secret abc123 --yes

# List invitations you sent that are still pending
li connections sent

# Withdraw one of them (get the ID from connections sent)
li connections withdraw 7312345678901234567 --yes
```

### Search

```bash
# Search for people
li search people "rust developer" --count 20

# Search for jobs
li search jobs "senior backend engineer"

# Search for posts
li search posts "MCP server" --count 10

# React to post #2 from the last search results
li search react 2 --yes

# View profile #3 from the last people search
li search view 3

# Invite profile #4 from the last people search to connect
li search invite 4 --message "Saw your post on observability" --yes
```

### Company

```bash
# View company info
li company view microsoft

# List company page followers (requires admin access)
li company followers getskillcheck --count 50
```

### Events

```bash
# View event details (ID from the event URL)
li events view 7447661801514938369

# List event attendees
li events attendees 7447661801514938369 --count 50
```

### Notifications

```bash
# List notifications
li notifications list --count 20

# Show everyone @-mentioned alongside you in the post behind notification #3
li notifications mentions 3
```

### Composite Commands

```bash
# Daily inbox: unread messages, invitations, notifications in one shot
li inbox

# Show inbox without spam filtering
li inbox --all

# Who do you know at a company?
li who miro
```

### JSON output

All commands support `--json` for machine-readable output:

```bash
li profile me --json | jq '.firstName'
li feed list --json --count 5 | jq '.elements[].text'
```

### Shell completions

```bash
# Generate completions for your shell
li completions zsh > ~/.zfunc/_li
li completions bash > ~/.local/share/bash-completion/completions/li
li completions fish > ~/.config/fish/completions/li.fish
```

## API Library

The `linkedin-api` crate can be used as a standalone Rust library:

```toml
[dependencies]
linkedin-api = { path = "linkedin/linkedin-api" }
```

It provides:

- `LinkedInClient` -- HTTP client with cookie jar, auth header decoration, and CSRF handling
- `Session` -- session management (load, save, validate)
- Typed request/response models for all supported endpoints
- Rest.li protocol handling (headers, pagination, union unwrapping)

Key dependencies: reqwest (with cookies + JSON), serde, chrono, thiserror, tokio.

## Architecture

### Auth model

Authentication uses cookie-based sessions rather than OAuth2 app tokens:

1. User provides a `li_at` cookie extracted from a browser session
2. The client also requires a CSRF token (`JSESSIONID` cookie) which is echoed as the `csrf-token` header
3. Sessions are persisted locally and reused across CLI invocations

### API transport

LinkedIn uses two API styles, both in active use:

- **Rest.li 2.0** -- LinkedIn's custom REST framework. Requires `X-RestLi-Protocol-Version: 2.0.0` and `X-RestLi-Method` headers. Responses wrap data in `elements` arrays with `paging` metadata.
- **GraphQL (Voyager/Dash)** -- Newer endpoints use GraphQL queries with hardcoded query IDs (`queryId` parameter). The app is progressively migrating from Rest.li to Dash.

### Required headers

Every request includes a set of headers that mimic the Android app: `User-Agent`, `X-Li-Lang`, `X-Li-Track`, `Accept-Language`, and the CSRF token header.

## Limitations

- **TLS fingerprint mismatch**: The library uses rustls, not Chrome/BoringSSL. LinkedIn may detect this difference. Switching to `boring-tls` (BoringSSL bindings for reqwest) would improve fingerprint fidelity. See `re/tls_configuration.md`.
- **Query ID brittleness**: GraphQL (Dash) endpoints use hardcoded `queryId` values extracted from the APK. These may change with app updates, requiring re-extraction.
- **Write operations**: Posting, commenting, messaging, and connection requests hit LinkedIn's live systems. These may trigger additional validation, CAPTCHA challenges, or rate limiting that read-only operations do not.
- **Rate limiting**: LinkedIn actively detects automated access. Excessive requests can lead to CAPTCHA challenges or account restrictions. The client sends requests one at a time, at least 1 second apart (`DEFAULT_MIN_REQUEST_INTERVAL_MS`), but scripts that run many commands back to back can still trip LinkedIn's limits.
- **No real-time messaging**: The current implementation uses request/response only. LinkedIn's real-time messaging system (long-poll / SSE) is documented but not implemented.

## Security

- **Tokens and credentials** live in the session directory above, outside the repo. The repo's `secrets/` folder is gitignored for local captures. Never commit cookies, session files, or captured API responses.
- **PII scan** before any push to remote. Captured responses often contain names, emails, profile URLs, and other personal data.
- **Session files** (`session.json`, and `browser_cookies.json` if you use one) contain your `li_at` cookie. The CLI writes `session.json` readable only by you (mode 0600). It only reads `browser_cookies.json`, so set that file's permissions yourself (`chmod 600`). Protect this file as you would a password.
- **Never commit** APK files, decompiled output, or raw API responses.

## Project Structure

```
linkedin/
  linkedin-api/     Rust library crate (client, auth, models, services)
  linkedin-cli/     Rust binary crate (clap CLI)
re/                 Reverse engineering documentation
secrets/            Tokens, captured responses, PII (gitignored)
shell.nix           Nix development environment
Justfile            Build recipes
```
