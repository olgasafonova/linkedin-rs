use serde_json::Value;

use linkedin_api::client::{ConversationCategory, LinkedInClient};
use linkedin_api::error::Error as ApiError;
use linkedin_api::models::{ConnectionsResponse, Paging};
use linkedin_api::urn::{ConversationUrn, ProfileUrn};

use crate::connections::accept_command;
use crate::error::{exit_code, CliError, CliResult};
use crate::graphql_print::{print_graphql_conversation, print_graphql_message};
use crate::session::load_session_client;
use crate::spam::{is_spam_conversation, is_spam_invitation};
use crate::util::{truncate_with_ellipsis, Confirmation};

/// URN prefixes recognised as already-resolved member identifiers.
const PROFILE_URN_PREFIXES: &[&str] = &[
    "urn:li:fsd_profile:",
    "urn:li:member:",
    "urn:li:fs_miniProfile:",
];

/// Pretty-print a JSON value to stdout.
fn print_json(value: &Value) -> CliResult<()> {
    let pretty = serde_json::to_string_pretty(value)?;
    println!("{}", pretty);
    Ok(())
}

/// Read a string field that may be either a bare string or a `{text: "..."}`
/// object. LinkedIn's GraphQL responses use both shapes interchangeably for
/// participant names.
fn flexible_text(value: Option<&Value>) -> Option<&str> {
    let v = value?;
    v.get("text")
        .and_then(|t| t.as_str())
        .or_else(|| v.as_str())
}

/// Build "First Last" from a member-shaped value, returning None if both
/// names are missing or empty.
fn extract_member_name(member: &Value) -> Option<String> {
    let first = flexible_text(member.get("firstName")).unwrap_or("");
    let last = flexible_text(member.get("lastName")).unwrap_or("");
    if first.is_empty() && last.is_empty() {
        None
    } else {
        Some(format!("{} {}", first, last).trim().to_string())
    }
}

/// Read a message's body text. Handles both the bare-string and the
/// `{text: "..."}` shapes.
fn extract_message_body(msg: &Value) -> Option<String> {
    let body = msg.get("body")?;
    if body.is_string() {
        return body.as_str().map(str::to_string);
    }
    body.get("text")
        .and_then(|t| t.as_str())
        .map(str::to_string)
}

/// `elements` array from a wrapper response, defaulting to empty.
fn elements_slice(value: &Value) -> &[Value] {
    value
        .get("elements")
        .and_then(|e| e.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[])
}

/// What `inbox` does with likely recruiter spam: `--all` shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spam {
    Hide,
    Show,
}

impl Spam {
    pub fn from_all_flag(all: bool) -> Self {
        if all {
            Self::Show
        } else {
            Self::Hide
        }
    }
}

/// Handle `inbox [--json] [--all]`.
///
/// Shows a daily summary: unread messages, pending invitations, and
/// recent unread notifications in one view. Filters likely recruiter
/// spam by default; use `--all` to see everything.
pub async fn cmd_inbox(raw_json: bool, spam: Spam) -> CliResult<()> {
    let (client, _path) = load_session_client()?;

    // Fetch all three concurrently. The client's request throttle still
    // serialises the actual sends, but tokio::join! lets each response
    // parse while the next request is queued, saving the gap between
    // sequential awaits.
    let (conversations_res, invitations_res, notifications_res) = tokio::join!(
        client.get_conversations(10, None),
        client.get_invitations(0, 10),
        client.get_notifications(0, 10),
    );
    let conversations = conversations_res.map_err(CliError::during("failed to fetch messages"))?;
    let invitations = invitations_res.map_err(CliError::during("failed to fetch invitations"))?;
    let notifications =
        notifications_res.map_err(CliError::during("failed to fetch notifications"))?;

    if raw_json {
        let combined = serde_json::json!({
            "unreadMessages": conversations,
            "pendingInvitations": invitations,
            "recentNotifications": notifications,
        });
        return print_json(&combined);
    }

    print_unread_messages_section(&conversations, spam);
    println!();
    print_pending_invitations_section(&invitations, spam);
    println!();
    print_unread_notifications_section(&notifications);
    Ok(())
}

fn print_unread_messages_section(conversations: &Value, spam: Spam) {
    let unread: Vec<&Value> = elements_slice(conversations)
        .iter()
        .filter(|c| is_unread_conversation(c))
        .collect();

    let (displayed, spam_count) = filter_spam(unread.as_slice(), spam, is_spam_conversation);

    println!("Unread Messages ({})", displayed.len());
    println!("---");
    if displayed.is_empty() {
        println!("  (all caught up)");
    } else {
        for (i, conv) in displayed.iter().enumerate() {
            print_inbox_conversation(i + 1, conv);
        }
    }
    if spam_count > 0 {
        println!(
            "  ({} recruiter message(s) hidden, use --all to show)",
            spam_count
        );
    }
}

fn is_unread_conversation(conv: &Value) -> bool {
    let read_false = conv.get("read").and_then(|r| r.as_bool()) == Some(false);
    let has_unread = conv
        .get("unreadCount")
        .and_then(|n| n.as_u64())
        .unwrap_or(0)
        > 0;
    read_false || has_unread
}

/// Split a slice into (displayed, hidden_count) using `is_spam`. With
/// `Spam::Show` everything is displayed and the hidden count is 0.
fn filter_spam<'a, F>(items: &[&'a Value], spam: Spam, is_spam: F) -> (Vec<&'a Value>, usize)
where
    F: Fn(&Value) -> bool,
{
    if spam == Spam::Show {
        return (items.to_vec(), 0);
    }
    let mut displayed = Vec::with_capacity(items.len());
    let mut hidden = 0usize;
    for item in items {
        if is_spam(item) {
            hidden += 1;
        } else {
            displayed.push(*item);
        }
    }
    (displayed, hidden)
}

fn print_inbox_conversation(index: usize, conv: &Value) {
    let title = conv.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let names = extract_conversation_names(conv);
    let display = if !title.is_empty() {
        title.to_string()
    } else if !names.is_empty() {
        names.join(", ")
    } else {
        "(unknown)".to_string()
    };
    let conv_id = conversation_id(conv);
    let last_msg = first_message_body(conv).unwrap_or_default();
    let unread_count = conv
        .get("unreadCount")
        .and_then(|n| n.as_u64())
        .unwrap_or(1);

    println!("  [{}] {} ({} unread)", index, display, unread_count);
    if !last_msg.is_empty() {
        println!("      {}", truncate_with_ellipsis(&last_msg, 80));
    }
    println!("      read: messages read {}", conv_id);
}

fn conversation_id(conv: &Value) -> String {
    let backend_urn = conv
        .get("backendUrn")
        .and_then(|u| u.as_str())
        .unwrap_or("");
    backend_urn
        .strip_prefix("urn:li:messagingThread:")
        .unwrap_or(backend_urn)
        .to_string()
}

fn first_message_body(conv: &Value) -> Option<String> {
    conv.get("messages")
        .and_then(|m| m.get("elements"))
        .and_then(|e| e.as_array())
        .and_then(|arr| arr.first())
        .and_then(extract_message_body)
}

fn print_pending_invitations_section(invitations: &Value, spam: Spam) {
    let inv_refs: Vec<&Value> = elements_slice(invitations).iter().collect();
    let (displayed, spam_count) = filter_spam(inv_refs.as_slice(), spam, is_spam_invitation);

    println!("Pending Invitations ({})", displayed.len());
    println!("---");
    if displayed.is_empty() {
        println!("  (none)");
    } else {
        for (i, inv) in displayed.iter().enumerate() {
            print_inbox_invitation(i + 1, inv);
        }
    }
    if spam_count > 0 {
        println!(
            "  ({} recruiter invitation(s) hidden, use --all to show)",
            spam_count
        );
    }
}

fn print_inbox_invitation(index: usize, inv: &Value) {
    let name = nested_text(inv, &["title", "text"]).unwrap_or("(unknown)");
    let headline = nested_text(inv, &["subtitle", "text"]).unwrap_or("");
    let sent_time = inv
        .get("sentTimeLabel")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let invitation = inv.get("invitation");
    let invitation_id = invitation
        .and_then(|i| i.get("entityUrn"))
        .and_then(|v| v.as_str())
        .and_then(|u| u.rsplit(':').next())
        .unwrap_or("");
    let secret = invitation
        .and_then(|i| i.get("sharedSecret"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    print!("  [{}] {}", index, name);
    if !sent_time.is_empty() {
        print!("  ({})", sent_time);
    }
    println!();
    if !headline.is_empty() {
        println!("      {}", truncate_with_ellipsis(headline, 60));
    }
    if !invitation_id.is_empty() {
        println!("      accept: {}", accept_command(invitation_id, secret));
    }
}

/// Walk a nested object path, returning the final string if every step
/// resolves and the leaf is a string.
fn nested_text<'a>(value: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut current = value;
    for key in path {
        current = current.get(key)?;
    }
    current.as_str()
}

fn print_unread_notifications_section(notifications: &Value) {
    let unread: Vec<&Value> = elements_slice(notifications)
        .iter()
        .filter(|n| n.get("read").and_then(|r| r.as_bool()) == Some(false))
        .collect();

    println!("Unread Notifications ({})", unread.len());
    println!("---");
    if unread.is_empty() {
        println!("  (all read)");
        return;
    }
    for (i, notif) in unread.iter().take(5).enumerate() {
        let headline = nested_text(notif, &["headline", "text"]).unwrap_or("(no headline)");
        let kicker = nested_text(notif, &["kicker", "text"]).unwrap_or("");
        print!("  [{}] {}", i + 1, truncate_with_ellipsis(headline, 80));
        if !kicker.is_empty() {
            print!("  ({})", kicker);
        }
        println!();
    }
    if unread.len() > 5 {
        println!("  ... and {} more", unread.len() - 5);
    }
}

/// Handle `who <company> [--json]`.
///
/// Shows your network overlap with a company: connections who work there,
/// profile viewers from there, recent messages with people there, and
/// key people at the company. A check whose request fails is reported as not
/// done; only an expired session stops the command.
pub async fn cmd_who(company_slug: &str, raw_json: bool) -> CliResult<()> {
    let (client, _path) = load_session_client()?;

    eprintln!("Looking up {}...", company_slug);
    let company_data = client.get_company(company_slug).await?;
    let company = summarize_company(&company_data, company_slug);
    let name_lower = company.name.to_lowercase();
    let slug_lower = company_slug.to_lowercase();

    eprintln!("Scanning connections...");
    let connections = scan_connections_at(&client, &name_lower, &slug_lower).await?;

    eprintln!("Checking profile viewers...");
    let viewers = Check::new(scan_viewers_at(&client, &company.name, &name_lower).await)?;

    eprintln!("Checking messages...");
    let messages = Check::new(scan_messages_with(&client, &name_lower).await)?;

    eprintln!("Searching people at {}...", company.name);
    let people =
        Check::new(search_people_at(&client, &company.name, &name_lower, &slug_lower).await)?;

    let findings = WhoFindings {
        company,
        connections,
        viewers,
        messages,
        people,
    };
    if raw_json {
        return print_json(&who_json(&findings));
    }
    print_who_report(&findings);
    Ok(())
}

/// The result of one check behind `li who`. A check that failed must not look
/// like a check that found nobody.
#[derive(Debug)]
enum Check<T> {
    Done(Vec<T>),
    Failed(CliError),
}

impl<T> Check<T> {
    /// An expired session is returned as an error, because every later request
    /// would fail too and the error says how to log in again. After any other
    /// failure the other checks still have something to show.
    fn new(result: Result<Vec<T>, ApiError>) -> CliResult<Self> {
        match result.map_err(CliError::from) {
            Ok(found) => Ok(Check::Done(found)),
            Err(e) if e.exit_code() == exit_code::AUTH => Err(e),
            Err(e) => Ok(Check::Failed(e)),
        }
    }

    /// What the check found; nothing when it failed.
    fn found(&self) -> &[T] {
        match self {
            Check::Done(found) => found,
            Check::Failed(_) => &[],
        }
    }

    fn error(&self) -> Option<&CliError> {
        match self {
            Check::Done(_) => None,
            Check::Failed(e) => Some(e),
        }
    }
}

/// Aggregated network-overlap findings for `cmd_who`. Lets the print
/// helpers take one argument instead of five.
struct WhoFindings {
    company: CompanySummary,
    connections: Vec<ConnectionMatch>,
    viewers: Check<ViewerMatch>,
    messages: Check<MessageMatch>,
    people: Check<PersonMatch>,
}

impl WhoFindings {
    /// The checks that failed, by the name they have in the JSON output.
    fn failed_checks(&self) -> Vec<(&'static str, &CliError)> {
        [
            ("viewers", self.viewers.error()),
            ("messages", self.messages.error()),
            ("people", self.people.error()),
        ]
        .into_iter()
        .filter_map(|(check, error)| Some((check, error?)))
        .collect()
    }
}

struct CompanySummary {
    name: String,
    slug: String,
    hq: String,
    hq_country: String,
    staff: u64,
    industry: String,
    tagline: String,
}

struct ConnectionMatch {
    name: String,
    headline: String,
    public_id: String,
}

#[derive(Debug)]
struct ViewerMatch {
    name: String,
    headline: String,
}

struct MessageMatch {
    name: String,
    last_msg: String,
    conv_id: String,
}

struct PersonMatch {
    name: String,
    headline: String,
    degree: String,
    public_id: String,
}

fn summarize_company(company: &serde_json::Value, slug: &str) -> CompanySummary {
    let name = company
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(slug)
        .to_string();
    let hq = company
        .get("headquarter")
        .and_then(|h| h.get("city"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let hq_country = company
        .get("headquarter")
        .and_then(|h| h.get("country"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let staff = company
        .get("staffCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let industry = company
        .get("companyIndustries")
        .and_then(|arr| arr.as_array())
        .and_then(|a| a.first())
        .and_then(|i| i.get("localizedName"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let tagline = company
        .get("tagline")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    CompanySummary {
        name,
        slug: slug.to_string(),
        hq,
        hq_country,
        staff,
        industry,
        tagline,
    }
}

async fn scan_connections_at(
    client: &LinkedInClient,
    name_lower: &str,
    slug_lower: &str,
) -> CliResult<Vec<ConnectionMatch>> {
    let mut matches = Vec::new();
    let page_size = 40u32;
    let mut offset = 0u32;
    loop {
        let value = client.get_connections(offset, page_size).await?;
        let resp: ConnectionsResponse = serde_json::from_value(value)
            .map_err(|e| CliError::Other(format!("parse error: {e}")))?;

        matches.extend(
            resp.elements
                .iter()
                .filter_map(|el| match_connection_at(el, name_lower, slug_lower)),
        );

        let page_count = resp.elements.len() as u32;
        if scan_page_exhausted(page_count, page_size, offset, resp.paging.as_ref()) {
            break;
        }
        offset += page_count;
    }
    Ok(matches)
}

/// True when the current page is the last one: either short (fewer rows than
/// `page_size`) or we've reached `paging.total`.
fn scan_page_exhausted(
    page_count: u32,
    page_size: u32,
    offset: u32,
    paging: Option<&Paging>,
) -> bool {
    if page_count < page_size {
        return true;
    }
    paging
        .and_then(|p| p.total)
        .is_some_and(|total| offset + page_count >= total)
}

fn match_connection_at(
    element: &serde_json::Value,
    name_lower: &str,
    slug_lower: &str,
) -> Option<ConnectionMatch> {
    let mini = element.get("miniProfile")?;
    let headline = mini
        .get("occupation")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let h_lower = headline.to_lowercase();
    if !h_lower.contains(name_lower) && !h_lower.contains(slug_lower) {
        return None;
    }
    let first = mini.get("firstName").and_then(|v| v.as_str()).unwrap_or("");
    let last = mini.get("lastName").and_then(|v| v.as_str()).unwrap_or("");
    let public_id = mini
        .get("publicIdentifier")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    Some(ConnectionMatch {
        name: format!("{} {}", first, last).trim().to_string(),
        headline: headline.to_string(),
        public_id: public_id.to_string(),
    })
}

async fn scan_viewers_at(
    client: &LinkedInClient,
    company_name: &str,
    name_lower: &str,
) -> Result<Vec<ViewerMatch>, ApiError> {
    let viewers_data = client.get_profile_viewers().await?;
    Ok(elements_slice(&viewers_data)
        .iter()
        .filter(|el| viewer_card_mentions(el, name_lower))
        .map(|_| ViewerMatch {
            name: "(viewer from company)".to_string(),
            headline: company_name.to_string(),
        })
        .collect())
}

/// True when the WvmpViewersCard nested under `el` contains an insight card
/// whose serialized form mentions `name_lower`. The cards are deeply nested
/// under `value.com.linkedin.voyager.identity.me.WvmpViewersCard.insightCards`,
/// then again under each card's WvmpSummaryInsightCard.
fn viewer_card_mentions(el: &serde_json::Value, name_lower: &str) -> bool {
    let el_str = serde_json::to_string(el).unwrap_or_default();
    if !el_str.to_lowercase().contains(name_lower) {
        return false;
    }
    el.pointer("/value/com.linkedin.voyager.identity.me.WvmpViewersCard/insightCards")
        .and_then(|cards| cards.as_array())
        .and_then(|arr| arr.iter().find(|c| serialized_contains(c, name_lower)))
        .and_then(|card| {
            card.pointer("/value/com.linkedin.voyager.identity.me.WvmpSummaryInsightCard/cards")
                .and_then(|c| c.as_array())
                .and_then(|arr| arr.iter().find(|c| serialized_contains(c, name_lower)))
        })
        .is_some()
}

fn serialized_contains(value: &serde_json::Value, needle: &str) -> bool {
    serde_json::to_string(value)
        .unwrap_or_default()
        .to_lowercase()
        .contains(needle)
}

async fn scan_messages_with(
    client: &LinkedInClient,
    name_lower: &str,
) -> Result<Vec<MessageMatch>, ApiError> {
    let conversations = client.get_conversations(20, None).await?;
    Ok(elements_slice(&conversations)
        .iter()
        .filter(|conv| serialized_contains(conv, name_lower))
        .map(extract_message_match)
        .collect())
}

fn extract_message_match(conv: &serde_json::Value) -> MessageMatch {
    let names = extract_conversation_names(conv);
    let last_msg = conv
        .get("messages")
        .and_then(|m| m.get("elements"))
        .and_then(|e| e.as_array())
        .and_then(|arr| arr.first())
        .and_then(extract_message_body)
        .unwrap_or_default();
    let conv_id = conv
        .get("backendUrn")
        .and_then(|u| u.as_str())
        .and_then(|u| u.strip_prefix("urn:li:messagingThread:"))
        .unwrap_or("")
        .to_string();
    MessageMatch {
        name: names.join(", "),
        last_msg,
        conv_id,
    }
}

async fn search_people_at(
    client: &LinkedInClient,
    company_name: &str,
    name_lower: &str,
    slug_lower: &str,
) -> Result<Vec<PersonMatch>, ApiError> {
    let search_results = client.search_people(company_name, 0, 5).await?;
    Ok(elements_slice(&search_results)
        .iter()
        .filter_map(|el| el.get("items").and_then(|i| i.as_array()))
        .flatten()
        .filter_map(|item| match_search_person(item, name_lower, slug_lower))
        .collect())
}

fn match_search_person(
    item: &serde_json::Value,
    name_lower: &str,
    slug_lower: &str,
) -> Option<PersonMatch> {
    let er = item.pointer("/item/entityResult")?;
    let headline = er
        .get("primarySubtitle")
        .and_then(|t| t.get("text").and_then(|v| v.as_str()))
        .unwrap_or("");
    let h_lower = headline.to_lowercase();
    if !h_lower.contains(name_lower) && !h_lower.contains(slug_lower) {
        return None;
    }
    let title = er
        .get("title")
        .and_then(|t| t.get("text").and_then(|v| v.as_str()))
        .unwrap_or("");
    let badge = er
        .get("badgeText")
        .and_then(|t| t.get("text").and_then(|v| v.as_str()))
        .unwrap_or("");
    let nav_url = er
        .get("navigationUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let public_id = nav_url
        .strip_prefix("https://www.linkedin.com/in/")
        .and_then(|s| s.split('?').next())
        .unwrap_or("");
    Some(PersonMatch {
        name: title.to_string(),
        headline: headline.to_string(),
        degree: badge.to_string(),
        public_id: public_id.to_string(),
    })
}

/// The output of `li who --json`. `failed` lists the checks whose request
/// failed: their list is empty because nobody looked, not because nobody is there.
fn who_json(f: &WhoFindings) -> Value {
    serde_json::json!({
        "company": {
            "name": f.company.name,
            "slug": f.company.slug,
            "hq": format!("{}, {}", f.company.hq, f.company.hq_country),
            "staff": f.company.staff,
            "industry": f.company.industry,
        },
        "connections": f.connections
            .iter()
            .map(|c| serde_json::json!({"name": c.name, "headline": c.headline, "publicId": c.public_id}))
            .collect::<Vec<_>>(),
        "viewers": f.viewers.found()
            .iter()
            .map(|v| serde_json::json!({"name": v.name, "headline": v.headline}))
            .collect::<Vec<_>>(),
        "messages": f.messages.found()
            .iter()
            .map(|m| serde_json::json!({"name": m.name, "lastMessage": m.last_msg, "conversationId": m.conv_id}))
            .collect::<Vec<_>>(),
        "people": f.people.found()
            .iter()
            .map(|p| serde_json::json!({"name": p.name, "headline": p.headline, "degree": p.degree, "publicId": p.public_id}))
            .collect::<Vec<_>>(),
        "failed": f.failed_checks()
            .iter()
            .map(|(check, e)| serde_json::json!({"check": check, "error": e.to_string()}))
            .collect::<Vec<_>>(),
    })
}

fn print_who_report(f: &WhoFindings) {
    print_company_header(&f.company);
    print_connections_section(&f.connections);
    print_viewers_section(&f.company.name, f.viewers.found());
    print_messages_section(f.messages.found());
    if let Check::Done(people) = &f.people {
        print_people_section(&f.company.name, people);
    }
    if let Some(notice) = failed_checks_notice(f) {
        println!("{notice}");
    }
}

/// Which checks failed and why, or `None` when all of them were done.
fn failed_checks_notice(f: &WhoFindings) -> Option<String> {
    let failed = f.failed_checks();
    if failed.is_empty() {
        return None;
    }
    let lines: Vec<String> = failed
        .iter()
        .map(|(check, e)| format!("  {check}: {e}"))
        .collect();
    Some(format!(
        "Not checked, because the request failed:\n{}",
        lines.join("\n")
    ))
}

fn print_company_header(company: &CompanySummary) {
    println!("{}", company.name);
    let mut meta = Vec::new();
    if !company.hq.is_empty() {
        if company.hq_country.is_empty() {
            meta.push(company.hq.clone());
        } else {
            meta.push(format!("{}, {}", company.hq, company.hq_country));
        }
    }
    if company.staff > 0 {
        meta.push(format!("{} employees", company.staff));
    }
    if !company.industry.is_empty() {
        meta.push(company.industry.clone());
    }
    if !meta.is_empty() {
        println!("  {}", meta.join("  |  "));
    }
    if !company.tagline.is_empty() {
        println!("  \"{}\"", truncate_with_ellipsis(&company.tagline, 80));
    }
    println!();
}

fn print_connections_section(connections: &[ConnectionMatch]) {
    println!("Your connections there: {}", connections.len());
    for c in connections {
        println!("  {} ({})", c.name, c.public_id);
        println!("    {}", truncate_with_ellipsis(&c.headline, 80));
    }
    println!();
}

fn print_viewers_section(company_name: &str, viewers: &[ViewerMatch]) {
    if viewers.is_empty() {
        return;
    }
    println!(
        "Recent profile viewers from {}: {}",
        company_name,
        viewers.len()
    );
    for v in viewers {
        println!("  {} — {}", v.name, v.headline);
    }
    println!();
}

fn print_messages_section(messages: &[MessageMatch]) {
    if messages.is_empty() {
        return;
    }
    println!("Recent messages:");
    for m in messages {
        println!("  {}", m.name);
        println!("    \"{}\"", truncate_with_ellipsis(&m.last_msg, 80));
        println!("    read: messages read {}", m.conv_id);
    }
    println!();
}

fn print_people_section(company_name: &str, people: &[PersonMatch]) {
    if people.is_empty() {
        println!("No people found at {} in search.", company_name);
        return;
    }
    println!("People at {} (from search):", company_name);
    for p in people {
        println!("  {} {} ({})", p.name, p.degree, p.public_id);
        println!("    {}", truncate_with_ellipsis(&p.headline, 80));
    }
}

/// Extract participant names from a conversation element.
pub fn extract_conversation_names(conv: &Value) -> Vec<String> {
    conv.get("conversationParticipants")
        .and_then(|p| p.as_array())
        .map(|participants| {
            participants
                .iter()
                .filter_map(|p| {
                    p.get("participantType")
                        .and_then(|pt| pt.get("member"))
                        .and_then(extract_member_name)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Handle `messages list [--count N] [--before TS] [--category primary|spam] [--json]`.
///
/// Loads the session, fetches conversations from the requested inbox
/// category, and prints the results.
pub async fn cmd_messages_list(
    count: u32,
    created_before: Option<u64>,
    category: &str,
    raw_json: bool,
) -> CliResult<()> {
    let category: ConversationCategory = category.parse().map_err(CliError::Input)?;
    let (client, _path) = load_session_client()?;

    let value = client
        .get_conversations_by_category(count, created_before, category)
        .await?;

    if raw_json {
        return print_json(&value);
    }

    // The API client already unwraps the GraphQL envelope to
    // data.messengerConversationsByCategory, which contains { elements, paging }.
    let elements = value
        .get("elements")
        .and_then(|e| e.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();

    println!("Conversations ({})", elements.len());
    println!("---");

    if elements.is_empty() {
        println!("(no conversations)");
        return Ok(());
    }

    for (i, element) in elements.iter().enumerate() {
        let idx = i + 1;
        print_graphql_conversation(idx, element);
        println!();
    }

    Ok(())
}

/// Handle `messages read <conversation_id> [--before TS] [--json]`.
///
/// Loads the session, calls GET /voyager/api/messaging/conversations/{id}/events
/// with cursor-based pagination, and prints the messages.
pub async fn cmd_messages_read(
    conversation_id: &str,
    created_before: Option<u64>,
    count: usize,
    raw_json: bool,
) -> CliResult<()> {
    let (client, _path) = load_session_client()?;
    let conv_urn = ConversationUrn::from(conversation_id);

    let value = client
        .get_conversation_events(&conv_urn, created_before, count)
        .await?;

    if raw_json {
        return print_json(&value);
    }

    // The API client already unwraps the GraphQL envelope to
    // data.messengerMessagesByConversation, which contains { elements, paging }.
    let elements = value
        .get("elements")
        .and_then(|e| e.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();

    println!("Messages in {} ({})", conversation_id, elements.len());
    println!("---");

    if elements.is_empty() {
        println!("(no messages)");
        return Ok(());
    }

    for event in elements {
        print_graphql_message(event);
        println!();
    }

    Ok(())
}

/// Handle `messages send <recipient> <message> [--also <recipient>]... [--yes] [--json]`.
///
/// Resolves each recipient's public identifier to an fsd_profile URN, then
/// sends one message that starts a new conversation with all of them.
pub async fn cmd_messages_send(
    recipients: &[String],
    message: &str,
    confirmation: Confirmation,
    raw_json: bool,
) -> CliResult<()> {
    let names = recipients.join(", ");
    if confirmation == Confirmation::Missing {
        return Err(CliError::Input(send_confirmation_error(&names, message)));
    }

    let (client, _path) = load_session_client()?;
    let mut profile_urns = Vec::with_capacity(recipients.len());
    for recipient in recipients {
        let profile_urn = resolve_send_recipient(&client, recipient).await?;
        eprintln!("Recipient URN: {}", profile_urn);
        profile_urns.push(profile_urn);
    }

    eprintln!("Sending message...");
    let value = client.send_group_message(&profile_urns, message).await?;

    if raw_json {
        print_json(&value)?;
    } else {
        println!("Message sent to {}", names);
    }
    Ok(())
}

fn send_confirmation_error(recipient: &str, message: &str) -> String {
    let preview = if message.chars().count() > 80 {
        let truncated: String = message.chars().take(80).collect();
        format!("{}…", truncated)
    } else {
        message.to_string()
    };
    format!(
        "this will send a REAL DIRECT MESSAGE to {} that they will see in \
         their inbox: \"{}\". Pass --yes to confirm.",
        recipient, preview
    )
}

/// Resolve a `messages send` recipient. Accepts a URN, a vanity slug, or
/// a "First Last" name (fuzzy-matched against connections).
async fn resolve_send_recipient(client: &LinkedInClient, recipient: &str) -> CliResult<ProfileUrn> {
    if PROFILE_URN_PREFIXES
        .iter()
        .any(|p| recipient.starts_with(p))
    {
        eprintln!("Using provided URN directly.");
        return Ok(ProfileUrn::from(recipient));
    }
    if recipient.contains(' ') {
        eprintln!("Searching connections for '{}'...", recipient);
        return resolve_recipient_by_name(client, recipient).await;
    }
    eprintln!("Resolving profile URN for '{}'...", recipient);
    // Typed propagation: see the note in `connections::resolve_invite_target`.
    Ok(client.resolve_profile_urn(recipient).await?)
}

/// One row of the name-fuzzy-match resolver. At least one of `slug` /
/// `urn` is always non-empty when this is constructed.
struct NameMatch {
    name: String,
    slug: String,
    urn: String,
}

/// Resolve a recipient name to a profile URN by searching connections.
///
/// Fetches connections (up to 200) and finds the best match for the
/// given name (case-insensitive substring match on first+last). If
/// multiple matches are found, lists them and asks the user to be more
/// specific.
async fn resolve_recipient_by_name(client: &LinkedInClient, name: &str) -> CliResult<ProfileUrn> {
    let matches = scan_connections_for_name(client, &name.to_lowercase()).await?;
    pick_unique_match(client, name, matches).await
}

/// Page through connections collecting every entry whose full name
/// contains `name_lower`. Caps at 200 connections scanned.
async fn scan_connections_for_name(
    client: &LinkedInClient,
    name_lower: &str,
) -> CliResult<Vec<NameMatch>> {
    let page_size = 40u32;
    let max_scan = 200u32;
    let mut offset = 0u32;
    let mut matches: Vec<NameMatch> = Vec::new();

    loop {
        let value = client
            .get_connections(offset, page_size)
            .await
            .map_err(CliError::during("failed to fetch connections"))?;
        let elements = elements_slice(&value);

        for conn in elements {
            if let Some(m) = match_connection_by_name(conn, name_lower) {
                matches.push(m);
            }
        }

        let page_count = elements.len() as u32;
        if page_count < page_size || offset + page_count >= max_scan {
            break;
        }
        offset += page_count;
    }

    Ok(matches)
}

fn match_connection_by_name(conn: &Value, name_lower: &str) -> Option<NameMatch> {
    let mini = conn.get("miniProfile")?;
    let first = mini.get("firstName").and_then(|v| v.as_str()).unwrap_or("");
    let last = mini.get("lastName").and_then(|v| v.as_str()).unwrap_or("");
    let full_name = format!("{} {}", first, last);
    if !full_name.to_lowercase().contains(name_lower) {
        return None;
    }
    let slug = mini
        .get("publicIdentifier")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let urn = mini
        .get("dashEntityUrn")
        .or_else(|| mini.get("entityUrn"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    Some(NameMatch {
        name: full_name.trim().to_string(),
        slug: slug.to_string(),
        urn: urn.to_string(),
    })
}

/// Resolve a single match to an fsd_profile URN. Returns an ambiguity
/// error if multiple matches were collected, or a not-found error if
/// none were.
async fn pick_unique_match(
    client: &LinkedInClient,
    name: &str,
    matches: Vec<NameMatch>,
) -> CliResult<ProfileUrn> {
    match matches.len() {
        0 => Err(CliError::Other(format!(
            "no connection found matching '{}'. Try a vanity slug instead.",
            name
        ))),
        1 => urn_for_match(client, &matches[0]).await,
        _ => Err(CliError::Input(format_ambiguous_error(name, &matches))),
    }
}

async fn urn_for_match(client: &LinkedInClient, m: &NameMatch) -> CliResult<ProfileUrn> {
    eprintln!("Matched: {} ({})", m.name, m.slug);
    if !m.urn.is_empty() {
        return Ok(ProfileUrn::from(
            m.urn.replace("fs_miniProfile", "fsd_profile"),
        ));
    }
    if !m.slug.is_empty() {
        return Ok(client.resolve_profile_urn(&m.slug).await?);
    }
    Err(CliError::Other(
        "matched connection has no URN or slug".to_string(),
    ))
}

fn format_ambiguous_error(name: &str, matches: &[NameMatch]) -> String {
    eprintln!("Multiple matches for '{}':", name);
    for (i, m) in matches.iter().enumerate() {
        eprintln!("  [{}] {} ({})", i + 1, m.name, m.slug);
    }
    format!(
        "ambiguous name '{}': {} matches found. Use a more specific name or the vanity slug.",
        name,
        matches.len()
    )
}

/// Handle `messages reply <conversation_id> <message> [--yes] [--json]`.
///
/// Sends a reply to an existing conversation thread.
pub async fn cmd_messages_reply(
    conversation_id: &str,
    message: &str,
    confirmation: Confirmation,
    raw_json: bool,
) -> CliResult<()> {
    if confirmation == Confirmation::Missing {
        return preview_thread_then_abort(conversation_id, message).await;
    }

    let (client, _path) = load_session_client()?;
    let conv_urn = ConversationUrn::from(conversation_id);
    eprintln!("Replying to conversation {}...", conversation_id);
    let value = client.reply_to_conversation(&conv_urn, message).await?;

    if raw_json {
        print_json(&value)?;
    } else {
        println!("Reply sent to conversation {}", conversation_id);
    }
    Ok(())
}

async fn preview_thread_then_abort(conversation_id: &str, message: &str) -> CliResult<()> {
    let (client, _path) = load_session_client()?;
    let conv_urn = ConversationUrn::from(conversation_id);
    let events = client
        .get_conversation_events(&conv_urn, None, 3)
        .await
        .map_err(CliError::during("failed to load conversation"))?;
    let elements = elements_slice(&events);
    let show = elements
        .get(elements.len().saturating_sub(3)..)
        .unwrap_or(elements);

    eprintln!("--- Last messages in thread ---");
    for msg in show {
        let sender = sender_display_name(msg);
        let body = extract_message_body(msg).unwrap_or_default();
        eprintln!("  {}: {}", sender, truncate_with_ellipsis(&body, 100));
    }
    eprintln!("---");
    eprintln!("Your reply: {}", message);
    eprintln!();
    Err(CliError::Input(
        "this will send a REAL MESSAGE in this LinkedIn conversation. Pass --yes to confirm."
            .to_string(),
    ))
}

/// Best-effort sender label. Prefers the structured member name; falls
/// back to the trailing segment of `hostIdentityUrn`, then "unknown".
fn sender_display_name(msg: &Value) -> String {
    let sender = msg.get("sender");
    let from_member = sender
        .and_then(|s| s.get("participantType"))
        .and_then(|pt| pt.get("member"))
        .and_then(extract_member_name);
    if let Some(name) = from_member {
        return name;
    }
    sender
        .and_then(|s| s.get("hostIdentityUrn"))
        .and_then(|u| u.as_str())
        .and_then(|u| u.strip_prefix("urn:li:fsd_profile:"))
        .unwrap_or("unknown")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spam_is_counted_when_hidden_and_listed_when_shown() {
        let (spam, friend) = (serde_json::json!("spam"), serde_json::json!("friend"));
        let items = [&spam, &friend];
        let is_spam = |item: &Value| item == "spam";
        assert_eq!(filter_spam(&items, Spam::Hide, is_spam), (vec![&friend], 1));
        assert_eq!(
            filter_spam(&items, Spam::Show, is_spam),
            (vec![&spam, &friend], 0)
        );
    }

    fn api_error(status: u16) -> ApiError {
        ApiError::Api {
            status,
            body: "blocked".to_string(),
            correlation_id: None,
        }
    }

    fn findings(people: Result<Vec<PersonMatch>, ApiError>) -> WhoFindings {
        let company = serde_json::json!({"name": "Acme"});
        WhoFindings {
            company: summarize_company(&company, "acme"),
            connections: Vec::new(),
            viewers: Check::Done(vec![ViewerMatch {
                name: "(viewer from company)".to_string(),
                headline: "Acme".to_string(),
            }]),
            messages: Check::Done(Vec::new()),
            people: Check::new(people).expect("the session is valid"),
        }
    }

    #[test]
    fn who_names_a_failed_check_and_keeps_what_the_others_found() {
        let findings = findings(Err(api_error(403)));

        let json = who_json(&findings);
        assert_eq!(json["people"], serde_json::json!([]));
        assert_eq!(json["viewers"].as_array().map(Vec::len), Some(1));
        assert_eq!(json["failed"].as_array().map(Vec::len), Some(1));
        assert_eq!(json["failed"][0]["check"], "people");

        let notice = failed_checks_notice(&findings).expect("one check failed");
        assert!(
            notice.starts_with("Not checked, because the request failed:\n  people: "),
            "{notice}"
        );
        assert!(notice.contains("HTTP 403"), "{notice}");
    }

    #[test]
    fn who_reports_no_failure_when_a_check_finds_nobody() {
        let findings = findings(Ok(Vec::new()));
        assert_eq!(who_json(&findings)["failed"], serde_json::json!([]));
        assert_eq!(failed_checks_notice(&findings), None);
    }

    #[test]
    fn who_stops_when_the_session_has_expired() {
        for expired in [ApiError::Auth("expired".to_string()), api_error(401)] {
            let err = Check::<ViewerMatch>::new(Err(expired)).expect_err("must stop");
            assert_eq!(err.exit_code(), exit_code::AUTH);
            assert!(err
                .hint()
                .is_some_and(|hint| hint.contains("li auth login")));
        }
    }
}
