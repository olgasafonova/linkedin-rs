# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html). LinkedIn's underlying APIs are not a stable contract; minor versions may break when LinkedIn rotates query IDs or retires endpoints.

## [Unreleased]

### Added

- **Single comment** — `feed view-comment <ref>` shows one comment, and `get_single_comment` / `CommentRef` expose it in the API. `<ref>` is a comment URN (`urn:li:fsd_comment:(…)` or `urn:li:comment:(…)`) or a "Copy link to comment" URL; the post is read from the reference, so it is never passed separately. A reference that names no comment is rejected offline (exit 4) before any request. Uses `SocialDashCommentsBySingleComment` (query hash `a84e91d6…`, variables `commentUrn` and `updateThreadUrn`), checked live on 03-12-2026 against a comment on a ugcPost-backed post; comments on share-backed posts are untested.
- **Profile URN cache** — `profile posts` now caches slug-to-URN lookups in `profile_urns.json` next to the session file (mode 0600), so a repeat run for the same member skips the 1 to 4 resolution requests. Slugs are matched case-insensitively. When a cached URN gets an HTTP 404, its entry is dropped and the next run resolves fresh. `messages send` and `connections invite` do not use the cache: a member can change their slug and someone else can claim the old one, the stale URN would still exist, and a DM or invite would go to the old owner. A malformed cache file is ignored with a warning.
- **Proxy support** — `ClientOptions { proxy_url }` and `LinkedInClient::with_options`/`options()`. When set, API requests route through an HTTP(S)/SOCKS proxy. The proxy URL is read from `LINKEDIN_PROXY_URL`, then `HTTPS_PROXY`, then `HTTP_PROXY` (blank values ignored); existing constructors preserve behaviour via `ClientOptions::from_env()`.
- **Spam inbox** — `messages list --category primary|spam` reads a specific inbox category via the new `ConversationCategory` enum and `get_conversations_by_category`. `get_conversations` stays as a `PrimaryInbox` wrapper so existing callers are unchanged. The category is validated offline before any network call.
- **Engagement rate** — `feed stats` now reports engagement rate (interactions ÷ views, where interactions = likes + comments + shares) per post and across the set, and as `engagement_rate_pct` in `--json`. Rendered `n/a` (JSON `null`) when a post has zero views. Pure computation over the already-fetched posts; no extra API call.

### Changed

- **`profile posts --with-first-comment`** — posts whose update reports `numComments: 0` no longer trigger a `get_comments` request (each one costs at least a second under the throttle); a stderr line says how many were skipped. A missing count is not read as zero, so those posts are still fetched. Checked against a live `memberShareFeed` response for another member on 03-12-2026: `socialDetail.totalSocialActivityCounts.numComments` is present on every post, `numViews` is not.
- **Profile resolution** — `resolve_profile_urn` no longer collapses every failure into `could not extract entityUrn from any profile endpoint`. It now returns `Error::ProfileResolution`, which carries a `ProfileResolutionFailure` classification (`RateLimited` / `SelfSlugUnsupported` / `NotFound` / `Inconclusive`) plus the per-endpoint outcomes that produced it, because those failures need opposite recoveries: wait, use a different endpoint, or fix the slug. Rate limiting is keyed on a real HTTP 429 that survived the client's retry loop or on LinkedIn's 999 bot-challenge status, never on response shape. `NotFound` requires every endpoint to report a clean absence (404 or empty); one odd status downgrades the verdict to `Inconclusive` rather than laundering it into "not found". An `Error::Auth` from any endpoint now short-circuits the whole resolver instead of being swallowed and reported as a missing profile. The CLI maps the classification to distinct exit codes (`NotFound` / `SelfSlugUnsupported` exit 4, `RateLimited` / `Inconclusive` exit 3) and distinct hints, and the three call sites that flattened the error into `CliError::Other(format!(…))` now propagate it typed.
- **Self-slug awareness** — `LinkedInClient` caches the signed-in member's own vanity slug (`known_self_public_id`, `set_self_public_id`, `my_public_id`), filled for free from any `/me` fetch and persisted in the session file as the optional `self_public_id` field (`serde(default)`, so older session files still load). `li profile me` and `li auth status` write it back. The self-slug check is three-valued, and "unknown" is never read as "not a self-slug". The slug resolvers are other-member endpoints (`identity/miniprofiles?q=memberIdentity`, `preload/custom-invite`), so a self-slug fails against them by construction — the resolver therefore short-circuits a known self-slug and resolves it via the `/me` profile URN instead, turning that by-construction failure into a working resolve. When the self slug is unknown up front, the four endpoints are tried first (so an endpoint that does answer for a self-slug still wins) and a single `/me` fetch on the failure path settles the verdict, resolving the URN when the slug turns out to be the caller's own.
- **Build** — added a tuned `[profile.release]` block (`lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`). Release `li` binary measures 6.2MB after the change (down from ~12MB at v0.1.0). Pruned `linkedin-cli`'s tokio feature set from `["full"]` to `["macros", "rt-multi-thread", "time"]` — the only features actually used by the CLI (`#[tokio::main]`, `tokio::join!`, `tokio::time::sleep`).

### Fixed

- **`messages read` only ever showed the start of a thread** — LinkedIn's `MessengerMessagesByConversation` query returns messages oldest-first and silently ignores the `deliveredBefore` variable, so `li messages read` returned the first 20 messages of any thread regardless of `--before`, and newer messages were unreachable. `get_conversation_events` now follows the `metadata.nextCursor` LinkedIn hands back (the only paging it honours) to the end of the thread, then filters and trims client-side. `messages read` shows the newest messages, `--before` now actually filters, and a new `--count` (default 20) sets how many. The same bug made the pre-send preview in `messages reply` show the *oldest* three messages as "Last messages in thread" on long threads; it now shows the real last three.
- **InMail replies fork a new thread** — `messages reply` (and `reply_to_conversation`) used to send `hostRecipientUrns` and rely on LinkedIn routing the reply to the matching recipient set. That works for regular member-to-member threads but silently created a *new* conversation for InMail/recruiter threads, while the CLI still printed a success receipt. The reply now pins the thread with `message.conversationUrn` (`urn:li:msg_conversation:(<mailbox>,<threadId>)`) and sends no `hostRecipientUrns`, matching the LinkedIn web client — captured from live traffic and verified end-to-end from the CLI (the reply lands in the same thread, no fork). A response-side check reports a thread mismatch as an error instead of a false success.

### Security

- **API errors** — `Error::Api` and `Error::Auth` now sanitize their Display output: LinkedIn URNs collapse to `urn:li:<type>:[…]`, email-shaped substrings collapse to `[email]`, and the body truncates to 200 bytes (at a UTF-8 char boundary) with a `…[N more bytes]` suffix. The raw `body` field on `Error::Api` remains unsanitized for programmatic inspection (the GraphQL retry classifier substring-matches on it). LinkedIn 4xx/5xx bodies routinely include connection names, conversation snippets, and member URNs; the CLI's `format!("API call failed: {e}")` no longer leaks them.
- **Auth** — browser cookies are now resolved from the session directory (`<data_dir>/linkedin/browser_cookies.json`), not the current working directory. Set `LINKEDIN_COOKIES_FILE` to override. Running `li` from a directory that happens to contain `secrets/browser_cookies.json` no longer silently swaps in those cookies. The "Using browser cookies from ..." log message now prints the absolute path so the active identity is verifiable.
- **Auth** — `LinkedInClient::with_browser_cookies` now validates cookie names against `[A-Za-z0-9_-]+` before passing them into the cookie jar. Names containing semicolons, equals signs, commas, control characters, or whitespace are silently skipped. Defense-in-depth posture; reqwest already rejected most malformed cookies in practice.
- **Auth** — `LinkedInClient::with_browser_cookies` now also rejects cookie values containing a double quote or an ASCII control character (CR, LF, NUL, DEL and the rest). Values with `;`, `,` or a space are wrapped in double quotes in the Set-Cookie string, so a value like `a"; Domain=x` closed the quotes early and added a `Domain` attribute of its own. Such cookies are now skipped, the same way bad names are. The validation lives in the new `cookie` module (`BrowserCookie`).

## [v0.1.0] - 2026-04-29

First public release. The CLI exposes 44 subcommands across 11 domains and the `linkedin-api` crate can be used as a standalone library.

### Added

- **Auth** — cookie-based session management (`auth login`, `auth status`, `auth logout`); `li_at` cookie loaded from flag, env var, or `secrets/browser_cookies.json`.
- **Profile** — `profile me`, `profile view`, `profile visit`, `profile viewers`, `profile audit`. Supports both Voyager REST and the Dash GraphQL `identityDashProfilesByMemberIdentity` finder; preload-page HTML scraping fallback for vanity slugs that the GraphQL endpoint won't resolve.
- **Feed** — `feed list`, `feed read`, `feed view`, `feed comments`, `feed react`, `feed unreact`, `feed comment`, `feed my-posts`, `feed reactions`, `feed stats`, `feed post`. Cache-warm path for index-based commands via `last_feed.json`. `feed view <urn>` falls back to the `highlightedFeed` finder for posts outside the top-50 window.
- **Messages** — `messages list`, `messages read`, `messages send`, `messages reply`. Cursor-based pagination via `--before <epoch_ms>`. Recipient resolution accepts public IDs, fsd_profile URNs, and full names (fuzzy-matched against connections).
- **Connections** — `connections list`, `connections invite`, `connections invite-batch`, `connections invitations`, `connections accept`, `connections withdraw`. Batch invites read from a file or stdin with configurable pacing. Send/withdraw use the Dash `voyagerRelationshipsDashInvitations` action endpoints.
- **Search** — `search people`, `search jobs`, `search posts`, `search react`, `search view`, `search invite`. Index-based actions read from per-kind cache (`last_search_<kind>.json`).
- **Company** — `company view`, `company followers`. Follower listing tries multiple endpoints since admin and non-admin paths differ.
- **Events** — `events view`, `events attendees`.
- **Notifications** — `notifications list`, `notifications mentions <N>`. Mentions extracts fsd_profile URNs from the underlying post's `attributesV2` after fetching via `get_post`.
- **Composite** — `inbox` (parallel fetch of conversations + invitations + notifications with optional spam filtering), `who <company>` (network overlap query).
- **Shell completions** — `completions <shell>` for bash, zsh, fish, powershell, elvish.
- **Confirmation gates** — `--yes` required on every command with a visible side effect on third parties: `feed react`, `feed comment`, `feed post`, `messages send`, `messages reply`, `connections withdraw`.
- **API library** — `LinkedInClient` with cookie jar, CSRF handling, automatic retry on transient GraphQL errors, request throttling (1 req/s default, mutex-guarded), exponential backoff (1-30s) with `Retry-After` honoring.

### Security

- Tokens, captured responses, and PII live in `secrets/` (gitignored). No real names committed to source.
- Session files written with `0o600` permissions at `~/.config/linkedin-cli/session.json`.

### Known limitations

- TLS fingerprint uses rustls (not Chrome/BoringSSL); LinkedIn may detect the difference.
- GraphQL query IDs are extracted from the APK and may rotate between LinkedIn app releases, requiring re-extraction.
- Real-time messaging (long-poll / SSE) is documented in `re/realtime_system.md` but not implemented.
- Some endpoint paths (notably the `feed view` permalink fallback and `notifications mentions` post-body shape) are best-effort against LinkedIn's documented action enums and have not been verified against fresh live captures. Errors will be informative.
