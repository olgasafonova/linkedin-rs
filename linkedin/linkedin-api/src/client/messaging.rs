//! Messaging API methods on `LinkedInClient`.

use std::str::FromStr;

use serde_json::Value;

use crate::error::Error;
use crate::urn::{ConversationUrn, ProfileUrn};

use super::internal::{graphql_params, restli_encode_string, take_array, unwrap_graphql};
use super::LinkedInClient;

/// Inbox category accepted by LinkedIn's `messengerConversationsByCategory`
/// GraphQL query. LinkedIn splits conversations into a focused primary inbox
/// and a filtered spam/other folder; this selects which one to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConversationCategory {
    /// The focused primary inbox — the default view.
    #[default]
    PrimaryInbox,
    /// The filtered spam / "other" folder.
    Spam,
}

impl ConversationCategory {
    /// Wire-format string sent to the GraphQL endpoint.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PrimaryInbox => "PRIMARY_INBOX",
            Self::Spam => "SPAM",
        }
    }
}

impl FromStr for ConversationCategory {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_uppercase().replace('-', "_").as_str() {
            "PRIMARY" | "PRIMARY_INBOX" | "INBOX" => Ok(Self::PrimaryInbox),
            "SPAM" | "OTHER" => Ok(Self::Spam),
            other => Err(format!(
                "unknown conversation category '{other}' (expected 'primary' or 'spam')"
            )),
        }
    }
}

impl LinkedInClient {
    /// Fetch up to `count` of the user's primary-inbox conversations,
    /// optionally only those last active before `created_before`.
    ///
    /// Thin wrapper over [`get_conversations_by_category`] pinned to
    /// [`ConversationCategory::PrimaryInbox`] for the many existing callers.
    pub async fn get_conversations(
        &self,
        count: u32,
        created_before: Option<u64>,
    ) -> Result<Value, Error> {
        self.get_conversations_by_category(
            count,
            created_before,
            ConversationCategory::PrimaryInbox,
        )
        .await
    }

    /// Fetch up to `count` conversations from a specific inbox `category`,
    /// newest first, optionally only those last active before
    /// `last_activity_before` (epoch millis).
    ///
    /// LinkedIn silently ignores a `lastActivityBefore` variable on this
    /// query (verified live 03-12-2026: the same page came back with and
    /// without it). The only paging it honours is the opaque
    /// `metadata.nextCursor` it hands back. This follows that cursor until
    /// `count` conversations pass the filter or the inbox runs out, and
    /// returns `{ elements, metadata }` like a single page.
    pub async fn get_conversations_by_category(
        &self,
        count: u32,
        last_activity_before: Option<u64>,
        category: ConversationCategory,
    ) -> Result<Value, Error> {
        let mailbox_urn = self.my_profile_urn().await?;
        let wanted = count as usize;
        let page_size = count.clamp(1, CONVERSATION_PAGE_SIZE);

        let mut kept: Vec<Value> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut cursor: Option<String> = None;
        let mut metadata = Value::Null;
        for _ in 0..MAX_CONVERSATION_PAGES {
            let vars =
                build_conversations_vars(mailbox_urn, category, page_size, cursor.as_deref());
            let params = graphql_params(
                &vars,
                "voyagerMessagingDashMessengerConversations.7dc50d3efc3953190125aca9c05f0af6",
                "MessengerConversationsByCategory",
            );
            let raw = self.graphql_get(&params).await?;
            let mut page = unwrap_graphql(raw, "messengerConversationsByCategory")?;
            let elements = take_array(&mut page, "elements");
            metadata = page
                .get_mut("metadata")
                .map(Value::take)
                .unwrap_or(Value::Null);
            let next = metadata
                .get("nextCursor")
                .and_then(|c| c.as_str())
                .map(str::to_string);
            let page_empty = elements.is_empty();
            keep_conversations(&mut kept, &mut seen, elements, last_activity_before);
            if kept.len() >= wanted || thread_exhausted(page_empty, &next, &cursor) {
                break;
            }
            cursor = next;
        }

        kept.truncate(wanted);
        Ok(serde_json::json!({ "elements": kept, "metadata": metadata }))
    }

    /// Send a message to a LinkedIn member via the Dash createMessage endpoint.
    pub async fn send_message(
        &self,
        recipient_profile_urn: &ProfileUrn,
        message_body: &str,
    ) -> Result<Value, Error> {
        self.send_group_message(std::slice::from_ref(recipient_profile_urn), message_body)
            .await
    }

    /// Start a new conversation with one or more members. With several
    /// recipients this creates a group conversation including all of them.
    pub async fn send_group_message(
        &self,
        recipient_profile_urns: &[ProfileUrn],
        message_body: &str,
    ) -> Result<Value, Error> {
        let my_urn = self.my_profile_urn().await?;
        let recipients: Vec<String> = recipient_profile_urns
            .iter()
            .map(|urn| urn.as_str().to_string())
            .collect();
        let payload = build_create_message_payload(
            my_urn,
            message_body,
            MessageTarget::NewConversation(&recipients),
        );

        self.post(
            "voyagerMessagingDashMessengerMessages?action=createMessage",
            &payload,
        )
        .await
    }

    /// Reply to an existing messaging conversation, pinning the reply to that
    /// exact thread with a `conversationUrn` in the payload.
    ///
    /// The earlier implementation sent `hostRecipientUrns` and relied on
    /// LinkedIn routing by recipient set, which silently forked InMail threads
    /// into a new conversation (observed live 14-08-2026). Capturing a live
    /// web reply to an InMail thread (15-08-2026, `secrets/inmail_reply_capture.md`)
    /// showed the web sends `message.conversationUrn` —
    /// `urn:li:msg_conversation:(<mailbox>,<threadId>)` — and no
    /// `hostRecipientUrns` at all. That URN pins the thread for InMail and
    /// regular conversations alike, so no per-type branching is needed and no
    /// conversation lookup is required to find recipients.
    ///
    /// `verify_reply_landed_in_thread` stays as a safety net: if a future API
    /// change ever misroutes the reply, the mismatch is reported as an error
    /// instead of a false success.
    pub async fn reply_to_conversation(
        &self,
        conversation_id: &ConversationUrn,
        message_body: &str,
    ) -> Result<Value, Error> {
        let my_urn = self.my_profile_urn().await?;
        let thread_id = ThreadId::parse(conversation_id.as_str());
        let conversation_urn = format!("urn:li:msg_conversation:({},{})", my_urn, thread_id);

        let payload = build_create_message_payload(
            my_urn,
            message_body,
            MessageTarget::Reply(&conversation_urn),
        );
        let response = self
            .post(
                "voyagerMessagingDashMessengerMessages?action=createMessage",
                &payload,
            )
            .await?;

        verify_reply_landed_in_thread(&response, thread_id)?;
        Ok(response)
    }

    /// Fetch the latest `count` messages in a conversation, optionally only
    /// those delivered before `created_before` (epoch millis).
    ///
    /// LinkedIn returns this query oldest-first and silently ignores a
    /// `deliveredBefore` variable, so a single request only ever yields the
    /// first page of the thread. The only paging it honours is the
    /// `metadata.nextCursor` it hands back, which walks forward. This follows
    /// that cursor to the end of the thread, then filters and trims
    /// client-side. Returns `{ elements, metadata }` like a single page.
    pub async fn get_conversation_events(
        &self,
        conversation_urn: &ConversationUrn,
        created_before: Option<u64>,
        count: usize,
    ) -> Result<Value, Error> {
        let raw = conversation_urn.as_str();
        let full_urn = if raw.starts_with("urn:li:msg_conversation:") {
            raw.to_string()
        } else {
            let thread_id = ThreadId::parse(raw);
            let profile_urn = self.my_profile_urn().await?;
            format!("urn:li:msg_conversation:({},{})", profile_urn, thread_id)
        };
        let encoded_urn = restli_encode_string(&full_urn);

        let mut all: Vec<Value> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut metadata = Value::Null;
        for _ in 0..MAX_MESSAGE_PAGES {
            let variables = match &cursor {
                Some(c) => format!(
                    "(conversationUrn:{},count:{},nextCursor:{})",
                    encoded_urn,
                    MESSAGE_PAGE_SIZE,
                    restli_encode_string(c)
                ),
                None => format!(
                    "(conversationUrn:{},count:{})",
                    encoded_urn, MESSAGE_PAGE_SIZE
                ),
            };
            let params = graphql_params(
                &variables,
                "voyagerMessagingDashMessengerMessages.7cde5843a127bbecc3de900d3894a74a",
                "MessengerMessagesByConversation",
            );
            let raw = self.graphql_get(&params).await?;
            let mut page = unwrap_graphql(raw, "messengerMessagesByConversation")?;
            let elements = take_array(&mut page, "elements");
            metadata = page
                .get_mut("metadata")
                .map(Value::take)
                .unwrap_or(Value::Null);
            let next = metadata
                .get("nextCursor")
                .and_then(|c| c.as_str())
                .map(str::to_string);
            let page_empty = elements.is_empty();
            all.extend(elements);
            if thread_exhausted(page_empty, &next, &cursor) {
                break;
            }
            cursor = next;
        }

        let elements = select_latest_messages(all, created_before, count);
        Ok(serde_json::json!({ "elements": elements, "metadata": metadata }))
    }
}

/// Messages per request when walking a thread. LinkedIn accepts larger
/// values; 100 keeps each response modest.
const MESSAGE_PAGE_SIZE: usize = 100;

/// Upper bound on requests per thread read (10,000 messages), so a cursor
/// that never terminates cannot loop forever.
const MAX_MESSAGE_PAGES: usize = 100;

/// True when the last page was empty or LinkedIn handed back no new cursor.
fn thread_exhausted(page_empty: bool, next: &Option<String>, current: &Option<String>) -> bool {
    page_empty || next.is_none() || next == current
}

/// Keep messages delivered strictly before `before` (if given), deduplicate
/// by `entityUrn`, sort oldest-first, and return the newest `count`.
fn select_latest_messages(messages: Vec<Value>, before: Option<u64>, count: usize) -> Vec<Value> {
    let delivered = |m: &Value| m.get("deliveredAt").and_then(|t| t.as_u64()).unwrap_or(0);
    let mut seen = std::collections::HashSet::new();
    let mut kept: Vec<Value> = messages
        .into_iter()
        .filter(|m| before.is_none_or(|b| delivered(m) < b))
        .filter(|m| match m.get("entityUrn").and_then(|u| u.as_str()) {
            Some(urn) => seen.insert(urn.to_string()),
            None => true,
        })
        .collect();
    kept.sort_by_key(delivered);
    let skip = kept.len().saturating_sub(count);
    kept.split_off(skip)
}

/// A bare messaging thread id (e.g. `2-abc123`), typed so it can't be
/// confused with the `urn:li:messagingThread:`-prefixed URN form of the
/// same identifier — the shape mix-up behind the InMail misroute bug.
#[derive(Clone, Copy, PartialEq)]
struct ThreadId<'a>(&'a str);

impl<'a> ThreadId<'a> {
    /// Parse from either a bare id or a full `messagingThread` URN.
    /// Idempotent: bare ids pass through unchanged.
    fn parse(urn: &'a str) -> Self {
        Self(urn.strip_prefix("urn:li:messagingThread:").unwrap_or(urn))
    }
}

impl std::fmt::Display for ThreadId<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Conversations per request when walking the inbox.
const CONVERSATION_PAGE_SIZE: u32 = 20;

/// Upper bound on requests per inbox read (2,000 conversations), so a cursor
/// that never terminates cannot loop forever.
const MAX_CONVERSATION_PAGES: usize = 100;

/// Append conversations last active strictly before `before` (if given),
/// skipping any `entityUrn` already kept. LinkedIn returns the inbox newest
/// first, so appending page by page keeps that order.
fn keep_conversations(
    kept: &mut Vec<Value>,
    seen: &mut std::collections::HashSet<String>,
    page: Vec<Value>,
    before: Option<u64>,
) {
    let active = |c: &Value| {
        c.get("lastActivityAt")
            .and_then(|t| t.as_u64())
            .unwrap_or(0)
    };
    for c in page {
        if before.is_some_and(|b| active(&c) >= b) {
            continue;
        }
        if let Some(urn) = c.get("entityUrn").and_then(|u| u.as_str()) {
            if !seen.insert(urn.to_string()) {
                continue;
            }
        }
        kept.push(c);
    }
}

/// Build the GraphQL `variables` tuple for `messengerConversationsByCategory`.
/// The `nextCursor` clause is appended only when LinkedIn handed back a
/// cursor on the previous page, matching the shapes captured from live traffic.
fn build_conversations_vars(
    mailbox_urn: &str,
    category: ConversationCategory,
    count: u32,
    next_cursor: Option<&str>,
) -> String {
    let encoded_urn = restli_encode_string(mailbox_urn);
    match next_cursor.filter(|c| !c.is_empty()) {
        Some(cursor) => format!(
            "(mailboxUrn:{},category:{},count:{},nextCursor:{})",
            encoded_urn,
            category.as_str(),
            count,
            restli_encode_string(cursor)
        ),
        None => format!(
            "(mailboxUrn:{},category:{},count:{})",
            encoded_urn,
            category.as_str(),
            count
        ),
    }
}

/// Build a synthesized (non-HTTP) API error with status 0.
fn synthesized_error(body: String) -> Error {
    Error::Api {
        status: 0,
        body,
        correlation_id: None,
    }
}

/// Check that the `createMessage` response's conversation URN matches the
/// thread we meant to reply to. LinkedIn routes replies by recipient set,
/// and when that heuristic fails the message lands in a brand-new thread
/// while the HTTP call still returns 200 — a success receipt that lies.
/// A missing URN in the response is not treated as a failure; only a
/// present-and-different one is.
fn verify_reply_landed_in_thread(response: &Value, requested: ThreadId<'_>) -> Result<(), Error> {
    let landed = response
        .pointer("/value/backendConversationUrn")
        .and_then(|u| u.as_str())
        .map(ThreadId::parse);
    match landed {
        Some(actual) if actual != requested => Err(synthesized_error(format!(
            "message was SENT but landed in a different conversation \
             ('{}' instead of '{}'): LinkedIn created a new thread rather \
             than replying. This happens on InMail threads.",
            actual, requested
        ))),
        _ => Ok(()),
    }
}

/// How a createMessage payload is addressed — the only structural difference
/// between starting a conversation and replying to one.
enum MessageTarget<'a> {
    /// A brand-new conversation, addressed by recipient profile URN(s) via
    /// `hostRecipientUrns`.
    NewConversation(&'a [String]),
    /// A reply to an existing thread, pinned by `message.conversationUrn`.
    /// Captured from a live web InMail reply (15-08-2026,
    /// `secrets/inmail_reply_capture.md`): the conversation URN keeps the reply
    /// in the existing thread instead of forking a new one, which
    /// `hostRecipientUrns`-based routing did for InMail threads.
    Reply(&'a str),
}

/// Build the `voyagerMessagingDashMessengerMessages?action=createMessage`
/// payload. The envelope is identical for new messages and replies; only the
/// addressing field differs, carried by [`MessageTarget`].
///
/// The `trackingId` must be 16 random bytes mapped via `byte as char`, NOT
/// base64-encoded — unlike `send_connection_request`. Without it, or with a
/// UUID/string value, the server returns `{"status": 400}` with no further
/// detail. See `re/send_message.md`.
fn build_create_message_payload(my_urn: &str, message_body: &str, target: MessageTarget) -> Value {
    let origin_token = uuid::Uuid::new_v4().to_string();
    let tracking_bytes: [u8; 16] = rand::random();
    let tracking_id: String = tracking_bytes.iter().map(|&b| b as char).collect();

    let mut message = serde_json::json!({
        "body": { "attributes": [], "text": message_body },
        "originToken": origin_token,
        "renderContentUnions": []
    });
    let mut payload = serde_json::json!({
        "mailboxUrn": my_urn,
        "trackingId": tracking_id,
        "dedupeByClientGeneratedToken": false
    });
    match target {
        MessageTarget::NewConversation(recipient_urns) => {
            payload["hostRecipientUrns"] = serde_json::json!(recipient_urns);
        }
        MessageTarget::Reply(conversation_urn) => {
            message["conversationUrn"] = serde_json::json!(conversation_urn);
        }
    }
    payload["message"] = message;
    payload
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(urn: &str, at: u64) -> Value {
        json!({ "entityUrn": urn, "deliveredAt": at })
    }

    fn urns(v: &[Value]) -> Vec<&str> {
        v.iter().map(|m| m["entityUrn"].as_str().unwrap()).collect()
    }

    #[test]
    fn select_latest_returns_newest_in_order() {
        let all = vec![msg("a", 1), msg("b", 2), msg("c", 3), msg("d", 4)];
        assert_eq!(urns(&select_latest_messages(all, None, 2)), ["c", "d"]);
    }

    #[test]
    fn select_latest_applies_before_filter_strictly() {
        let all = vec![msg("a", 1), msg("b", 2), msg("c", 3), msg("d", 4)];
        assert_eq!(urns(&select_latest_messages(all, Some(3), 20)), ["a", "b"]);
    }

    #[test]
    fn select_latest_dedupes_and_sorts_unordered_pages() {
        let all = vec![msg("c", 3), msg("a", 1), msg("c", 3), msg("b", 2)];
        assert_eq!(
            urns(&select_latest_messages(all, None, 20)),
            ["a", "b", "c"]
        );
    }

    #[test]
    fn category_parses_aliases_case_insensitively() {
        for s in ["primary", "PRIMARY_INBOX", "inbox", "Primary-Inbox"] {
            assert_eq!(s.parse(), Ok(ConversationCategory::PrimaryInbox));
        }
        for s in ["spam", "OTHER"] {
            assert_eq!(s.parse(), Ok(ConversationCategory::Spam));
        }
        assert!("archive".parse::<ConversationCategory>().is_err());
    }

    #[test]
    fn category_default_is_primary_inbox() {
        assert_eq!(
            ConversationCategory::default(),
            ConversationCategory::PrimaryInbox
        );
    }

    #[test]
    fn conversations_vars_omit_cursor_when_absent() {
        let vars = build_conversations_vars(
            "urn:li:fsd_profile:ME",
            ConversationCategory::Spam,
            20,
            None,
        );
        assert_eq!(
            vars,
            "(mailboxUrn:urn%3Ali%3Afsd_profile%3AME,category:SPAM,count:20)"
        );
    }

    #[test]
    fn conversations_vars_append_cursor_when_present() {
        let vars = build_conversations_vars(
            "urn:li:fsd_profile:ME",
            ConversationCategory::PrimaryInbox,
            10,
            Some("REVTQ0VORElORyYxNzk2MjExNjIwNzQ0JjItTW1N=="),
        );
        assert!(vars.contains("category:PRIMARY_INBOX,count:10"));
        assert!(vars.ends_with(",nextCursor:REVTQ0VORElORyYxNzk2MjExNjIwNzQ0JjItTW1N%3D%3D)"));
        assert!(!vars.contains("lastActivityBefore"));
    }

    #[test]
    fn conversations_vars_treat_empty_cursor_as_absent() {
        let vars = build_conversations_vars(
            "urn:li:fsd_profile:ME",
            ConversationCategory::PrimaryInbox,
            10,
            Some(""),
        );
        assert!(!vars.contains("nextCursor"));
    }

    #[test]
    fn keep_conversations_filters_by_before_and_dedupes_across_pages() {
        use serde_json::json;
        let mut kept = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let page1 = vec![
            json!({"entityUrn": "a", "lastActivityAt": 300}),
            json!({"entityUrn": "b", "lastActivityAt": 200}),
        ];
        let page2 = vec![
            json!({"entityUrn": "b", "lastActivityAt": 200}),
            json!({"entityUrn": "c", "lastActivityAt": 100}),
        ];
        keep_conversations(&mut kept, &mut seen, page1, Some(300));
        keep_conversations(&mut kept, &mut seen, page2, Some(300));
        let urns: Vec<&str> = kept
            .iter()
            .map(|c| c["entityUrn"].as_str().unwrap())
            .collect();
        assert_eq!(urns, ["b", "c"]);
    }

    #[test]
    fn reply_payload_pins_conversation_and_omits_recipients() {
        let convo = "urn:li:msg_conversation:(urn:li:fsd_profile:ME,2-abc123)";
        let p = build_create_message_payload(
            "urn:li:fsd_profile:ME",
            "hello",
            MessageTarget::Reply(convo),
        );
        assert_eq!(p["message"]["conversationUrn"], convo);
        assert_eq!(p["message"]["body"]["text"], "hello");
        // A reply must NOT carry hostRecipientUrns — that is the recipient-set
        // routing that forked InMail threads.
        assert!(p.get("hostRecipientUrns").is_none());
        assert_eq!(p["dedupeByClientGeneratedToken"], false);
        assert_eq!(
            p["trackingId"].as_str().map(|s| s.chars().count()),
            Some(16)
        );
    }

    #[test]
    fn new_message_payload_uses_recipients_not_conversation() {
        let recips = vec!["urn:li:fsd_profile:OTHER".to_string()];
        let p = build_create_message_payload(
            "urn:li:fsd_profile:ME",
            "hi",
            MessageTarget::NewConversation(&recips),
        );
        assert_eq!(p["hostRecipientUrns"][0], "urn:li:fsd_profile:OTHER");
        assert!(p["message"].get("conversationUrn").is_none());
    }

    #[test]
    fn reply_verification_passes_on_matching_thread() {
        let resp = json!({"value": {
            "backendConversationUrn": "urn:li:messagingThread:2-abc123"
        }});
        assert!(verify_reply_landed_in_thread(&resp, ThreadId("2-abc123")).is_ok());
    }

    #[test]
    fn reply_verification_tolerates_missing_urn() {
        assert!(verify_reply_landed_in_thread(&json!({}), ThreadId("2-abc123")).is_ok());
    }

    #[test]
    fn reply_verification_fails_on_new_thread() {
        let resp = json!({"value": {
            "backendConversationUrn": "urn:li:messagingThread:2-NEW"
        }});
        let err = verify_reply_landed_in_thread(&resp, ThreadId("2-abc123")).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("SENT"),
            "must state the message went out: {msg}"
        );
        assert!(msg.contains("new thread"), "must name the misroute: {msg}");
    }
}
