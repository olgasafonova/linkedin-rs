use serde_json::Value;

use linkedin_api::client::LinkedInClient;
use linkedin_api::models::{ConnectionsResponse, Paging};
use linkedin_api::urn::{InvitationUrn, ProfileUrn};

use crate::error::{CliError, CliResult};
use crate::session::load_session_client;
use crate::util::{print_paging_header, require_yes, truncate_with_ellipsis, Confirmation};

/// Options for `connections list`. Bundles the five-argument call into a
/// single struct so callers don't have to keep parameters straight by
/// position.
pub struct ConnectionsListOptions<'a> {
    pub start: u32,
    pub count: u32,
    pub fetch_all: bool,
    pub keyword_filter: Option<&'a str>,
    pub raw_json: bool,
}

/// Handle `connections list [--count N] [--start N] [--json]`.
///
/// Loads the session, calls GET /voyager/api/relationships/connections with
/// pagination params sorted by RECENTLY_ADDED, and prints the results.
pub async fn cmd_connections_list(opts: ConnectionsListOptions<'_>) -> CliResult<()> {
    let (client, _path) = load_session_client()?;

    if opts.fetch_all {
        return cmd_connections_list_all(&client, opts.keyword_filter, opts.raw_json).await;
    }

    let value = client.get_connections(opts.start, opts.count).await?;

    if opts.raw_json {
        return print_json(&value);
    }

    let resp: ConnectionsResponse = serde_json::from_value(value)
        .map_err(|e| CliError::Other(format!("failed to parse connections response: {e}")))?;

    if let Some(ref paging) = resp.paging {
        print_paging_header("Connections", paging);
    }
    if let Some(kw) = opts.keyword_filter {
        println!("  filter: \"{}\"", kw);
    }
    println!("---");

    if resp.elements.is_empty() {
        println!("(no connections)");
        return Ok(());
    }

    let kw_lower = opts.keyword_filter.map(str::to_lowercase);
    let rows = numbered_matches(&resp.elements, opts.start, kw_lower.as_deref());
    print_connection_rows(&rows);

    if rows.is_empty() {
        println!("(no matching connections)");
    }

    Ok(())
}

fn print_connection_rows(rows: &[(usize, &Value)]) {
    for (number, element) in rows {
        print_connection(*number, element);
        println!();
    }
}

/// The connections on a page that match the keyword, each with its number.
///
/// The number is the place in the whole list, so it depends on `start` (how
/// many connections come before this page) and never on how many were shown:
/// a filter leaves gaps, and the next page goes on where this one ended.
fn numbered_matches<'a>(
    elements: &'a [Value],
    start: u32,
    keyword_lower: Option<&str>,
) -> Vec<(usize, &'a Value)> {
    elements
        .iter()
        .enumerate()
        .filter(|(_, element)| {
            keyword_lower.is_none_or(|keyword| connection_matches_keyword(element, keyword))
        })
        .map(|(i, element)| (start as usize + i + 1, element))
        .collect()
}

/// Check whether a connection's name and headline contain the lowercase
/// `keyword`.
fn connection_matches_keyword(element: &Value, keyword_lower: &str) -> bool {
    let mini = element.get("miniProfile");
    let first = profile_str(mini, "firstName");
    let last = profile_str(mini, "lastName");
    let headline = profile_str(mini, "occupation");
    let searchable = format!("{} {} {}", first, last, headline).to_lowercase();
    searchable.contains(keyword_lower)
}

/// Read a string field from a `miniProfile`-shaped value.
fn profile_str<'a>(mini: Option<&'a Value>, key: &str) -> &'a str {
    mini.and_then(|m| m.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("")
}

/// Fetch all connections with auto-pagination.
///
/// Pages through the connections endpoint in batches of 40, printing
/// each connection as it arrives. The client's built-in rate limiter
/// handles throttling between requests.
pub async fn cmd_connections_list_all(
    client: &LinkedInClient,
    keyword_filter: Option<&str>,
    raw_json: bool,
) -> CliResult<()> {
    let page_size = 40u32;
    let mut offset = 0u32;
    let mut total_shown = 0usize;
    let mut all_elements: Vec<Value> = Vec::new();
    let kw_lower = keyword_filter.map(str::to_lowercase);

    loop {
        let resp = fetch_connections_page(client, offset, page_size).await?;

        if raw_json {
            all_elements.extend(resp.elements.clone());
        } else {
            if offset == 0 {
                print_fetch_all_header(&resp, keyword_filter);
            }
            let rows = numbered_matches(&resp.elements, offset, kw_lower.as_deref());
            print_connection_rows(&rows);
            total_shown += rows.len();
        }

        let page_count = resp.elements.len() as u32;
        if is_last_page(&resp, offset, page_count, page_size) {
            break;
        }
        offset += page_count;
        eprintln!("  fetched {}...", offset);
    }

    finalize_fetch_all(raw_json, total_shown, all_elements)
}

async fn fetch_connections_page(
    client: &LinkedInClient,
    offset: u32,
    page_size: u32,
) -> CliResult<ConnectionsResponse> {
    let value = client.get_connections(offset, page_size).await?;
    serde_json::from_value(value)
        .map_err(|e| CliError::Other(format!("failed to parse connections response: {e}")))
}

fn print_fetch_all_header(resp: &ConnectionsResponse, keyword_filter: Option<&str>) {
    let total = resp
        .paging
        .as_ref()
        .and_then(|p| p.total)
        .map(|t| t.to_string())
        .unwrap_or_else(|| "?".to_string());
    eprintln!("Fetching all connections (total: {})...", total);
    if let Some(kw) = keyword_filter {
        println!("  filter: \"{}\"", kw);
    }
    println!("---");
}

fn is_last_page(resp: &ConnectionsResponse, offset: u32, page_count: u32, page_size: u32) -> bool {
    if page_count < page_size {
        return true;
    }
    resp.paging
        .as_ref()
        .and_then(|p| p.total)
        .is_some_and(|total| offset + page_count >= total)
}

fn finalize_fetch_all(
    raw_json: bool,
    total_shown: usize,
    all_elements: Vec<Value>,
) -> CliResult<()> {
    if raw_json {
        let combined = serde_json::json!({
            "elements": all_elements,
            "total": all_elements.len(),
        });
        print_json(&combined)?;
    } else if total_shown == 0 {
        println!("(no matching connections)");
    } else {
        eprintln!("Total: {} connections", total_shown);
    }
    Ok(())
}

/// Refuse to send one invitation without `--yes`. `who` is the person as the
/// user knows them: the slug or URN they typed, or a name from a search.
pub fn confirm_invite(
    who: &str,
    message: Option<&str>,
    confirmation: Confirmation,
) -> CliResult<()> {
    require_yes(
        confirmation,
        &format!(
            "send a REAL CONNECTION REQUEST to {who} {}",
            note_label(message)
        ),
    )
}

/// Say whether a note goes with an invitation, and how it starts.
fn note_label(message: Option<&str>) -> String {
    match message {
        Some(text) => format!("with the note \"{}\"", truncate_with_ellipsis(text, 80)),
        None => "without a note".to_string(),
    }
}

/// Handle `connections invite <public_id_or_urn> [--message "text"] [--yes] [--json]`.
///
/// Resolves the target to a profile URN if a public identifier is given,
/// then sends a connection request via the normInvitations endpoint.
pub async fn cmd_connections_invite(
    public_id_or_urn: &str,
    message: Option<&str>,
    confirmation: Confirmation,
    raw_json: bool,
) -> CliResult<()> {
    confirm_invite(public_id_or_urn, message, confirmation)?;

    let (client, _path) = load_session_client()?;
    let profile_urn = resolve_invite_target(&client, public_id_or_urn).await?;

    let value = client
        .send_connection_request(&profile_urn, message)
        .await?;

    if raw_json {
        print_json(&value)?;
    } else {
        println!(
            "Connection request sent to {} ({})",
            public_id_or_urn, profile_urn
        );
        if message.is_some() {
            println!("  (with custom message)");
        }
    }

    Ok(())
}

/// Resolve a public ID to a profile URN, passing URNs through unchanged.
async fn resolve_invite_target(
    client: &LinkedInClient,
    public_id_or_urn: &str,
) -> CliResult<ProfileUrn> {
    if public_id_or_urn.starts_with("urn:li:") {
        return Ok(ProfileUrn::from(public_id_or_urn));
    }
    eprintln!("Resolving profile URN for '{}'...", public_id_or_urn);
    // Propagate the typed error rather than flattening it into a string:
    // `CliError::hint`/`exit_code` classify `ProfileResolution` by reason,
    // and a `format!` here would throw that classification away.
    Ok(client.resolve_profile_urn(public_id_or_urn).await?)
}

/// Parse a batch input list (one slug/URN per line).
///
/// Strips surrounding whitespace from each line and drops blank lines and
/// comments (lines starting with `#`). Inline trailing comments are kept
/// as-is — only full-line comments are filtered, since slugs never start
/// with `#` and a strict parser surprises less than a clever one.
fn parse_batch_targets(raw: &str) -> Vec<String> {
    raw.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.to_string())
        .collect()
}

/// The people a batch input list would invite. Refuses an empty list, and any
/// other list without `--yes`.
fn confirmed_batch_targets(
    raw: &str,
    message: Option<&str>,
    confirmation: Confirmation,
) -> CliResult<Vec<String>> {
    let targets = parse_batch_targets(raw);
    if targets.is_empty() {
        return Err(CliError::Other(
            "no targets in input (every line was blank or a comment)".to_string(),
        ));
    }
    let requests = match targets.len() {
        1 => "1 REAL CONNECTION REQUEST".to_string(),
        n => format!("{n} REAL CONNECTION REQUESTS"),
    };
    let names = truncate_with_ellipsis(&targets.join(", "), 200);
    require_yes(
        confirmation,
        &format!("send {requests} ({names}) {}", note_label(message)),
    )?;
    Ok(targets)
}

/// Read a batch source: either a path on disk, or `-` for stdin.
fn read_batch_input(from_file: &str) -> CliResult<String> {
    if from_file == "-" {
        let mut buf = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf)
            .map_err(|e| CliError::Other(format!("failed to read stdin: {e}")))?;
        Ok(buf)
    } else {
        std::fs::read_to_string(from_file)
            .map_err(|e| CliError::Other(format!("failed to read {}: {}", from_file, e)))
    }
}

/// Outcome of one row in a batch invite run. The `Fail` arm carries the
/// reason so the caller can surface it when `--stop-on-error` is set.
enum BatchRowResult {
    Ok,
    Fail(String),
}

/// Send one invite row. Logs to stdout, returns Ok/Fail for tally.
async fn invite_one(
    client: &LinkedInClient,
    target: &str,
    message: Option<&str>,
) -> BatchRowResult {
    let profile_urn = if target.starts_with("urn:li:") {
        ProfileUrn::from(target)
    } else {
        match client.resolve_profile_urn(target).await {
            Ok(u) => u,
            Err(e) => {
                println!("{}\tFAIL\tresolve: {}", target, e);
                return BatchRowResult::Fail(format!("resolve: {e}"));
            }
        }
    };

    match client.send_connection_request(&profile_urn, message).await {
        Ok(value) => {
            let invitation = value
                .get("value")
                .and_then(|v| v.get("invitationUrn"))
                .or_else(|| value.get("invitationUrn"))
                .and_then(|v| v.as_str())
                .unwrap_or("(no invitation urn)");
            println!("{}\tOK\t{}", target, invitation);
            BatchRowResult::Ok
        }
        Err(e) => {
            println!("{}\tFAIL\tsend: {}", target, e);
            BatchRowResult::Fail(format!("send: {e}"))
        }
    }
}

/// Options for `connections invite-batch`, bundled like
/// `ConnectionsListOptions` so callers don't mix up the two flags.
pub struct InviteBatchOptions<'a> {
    pub from_file: &'a str,
    pub message: Option<&'a str>,
    pub pacing_ms: u64,
    pub stop_on_error: bool,
    pub confirmation: Confirmation,
}

/// Handle `connections invite-batch --from-file <path|-> [--yes]`.
///
/// Sends a connection invitation to each line of the input list with a
/// configurable pacing delay between calls. Tab-separated status lines on
/// stdout, errors on stderr. Returns Err only when stop_on_error is set
/// and a per-line failure occurs; otherwise summarises with a final
/// success/fail count.
pub async fn cmd_connections_invite_batch(opts: InviteBatchOptions<'_>) -> CliResult<()> {
    let raw = read_batch_input(opts.from_file)?;
    let targets = confirmed_batch_targets(&raw, opts.message, opts.confirmation)?;

    let (client, _path) = load_session_client()?;
    let total = targets.len();
    let mut ok_count = 0usize;
    let mut fail_count = 0usize;

    for (i, target) in targets.iter().enumerate() {
        pace_between_rows(i, opts.pacing_ms).await;

        match invite_one(&client, target, opts.message).await {
            BatchRowResult::Ok => ok_count += 1,
            BatchRowResult::Fail(reason) if opts.stop_on_error => {
                return Err(CliError::Other(format!(
                    "stopped at #{} ({}): {}",
                    i + 1,
                    target,
                    reason
                )));
            }
            BatchRowResult::Fail(_) => fail_count += 1,
        }
    }

    eprintln!(
        "Batch complete: {} ok, {} failed (of {} total)",
        ok_count, fail_count, total
    );
    Ok(())
}

/// Sleep `pacing_ms` between batch rows. No-op on the first row or when
/// pacing is disabled.
async fn pace_between_rows(i: usize, pacing_ms: u64) {
    if i > 0 && pacing_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(pacing_ms)).await;
    }
}

/// Handle `connections invitations [--count N] [--start N] [--json]`.
///
/// Lists pending (received) connection invitations using the Dash GraphQL
/// `voyagerRelationshipsDashInvitationViews` endpoint.
pub async fn cmd_connections_invitations(start: u32, count: u32, raw_json: bool) -> CliResult<()> {
    let (client, _path) = load_session_client()?;

    let value = client.get_invitations(start, count).await?;

    if raw_json {
        return print_json(&value);
    }
    print_invitation_list(&value, start, "Pending invitations", print_invitation);
    Ok(())
}

/// Handle `connections sent [--count N] [--start N] [--json]`.
///
/// Lists pending connection invitations the member has sent, with the ID
/// that `connections withdraw` takes.
pub async fn cmd_connections_sent(start: u32, count: u32, raw_json: bool) -> CliResult<()> {
    let (client, _path) = load_session_client()?;

    let value = client.get_sent_invitations(start, count).await?;

    if raw_json {
        return print_json(&value);
    }
    print_invitation_list(&value, start, "Sent invitations", print_sent_invitation);
    Ok(())
}

/// Print a page of invitation views, one `print_view` call per row.
fn print_invitation_list(value: &Value, start: u32, label: &str, print_view: fn(usize, &Value)) {
    let paging: Option<Paging> = value
        .get("paging")
        .and_then(|p| serde_json::from_value(p.clone()).ok());
    if let Some(ref paging) = paging {
        print_paging_header(label, paging);
    }
    println!("---");

    let elements = value
        .get("elements")
        .and_then(|e| e.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[]);

    if elements.is_empty() {
        println!("(no pending invitations)");
        return;
    }

    for (i, element) in elements.iter().enumerate() {
        print_view(start as usize + i + 1, element);
        println!();
    }
}

/// Build a full `urn:li:fsd_invitation:*` URN, or pass through if already qualified.
fn build_invitation_urn(invitation_id: &str) -> String {
    if invitation_id.starts_with("urn:li:") {
        invitation_id.to_string()
    } else {
        format!("urn:li:fsd_invitation:{}", invitation_id)
    }
}

/// Report a finished invitation action: LinkedIn's answer with `--json`
/// (`null` when it was empty), otherwise one line.
fn print_invitation_done(
    value: &Value,
    done_label: &str,
    invitation_urn: &InvitationUrn,
    raw_json: bool,
) -> CliResult<()> {
    if raw_json {
        return print_json(value);
    }
    println!("{}: {}", done_label, invitation_urn);
    Ok(())
}

/// Refuse to accept an invitation without `--yes`.
fn confirm_accept(invitation_id: &str, confirmation: Confirmation) -> CliResult<()> {
    require_yes(
        confirmation,
        &format!("accept the invitation {invitation_id} and connect you with its sender"),
    )
}

/// Refuse to withdraw an invitation without `--yes`.
fn confirm_withdraw(invitation_id: &str, confirmation: Confirmation) -> CliResult<()> {
    require_yes(
        confirmation,
        &format!("withdraw your invitation {invitation_id}, which can't be undone"),
    )
}

/// Handle `connections accept <invitation_id> --secret <shared_secret> [--yes] [--json]`.
pub async fn cmd_connections_accept(
    invitation_id: &str,
    shared_secret: &str,
    confirmation: Confirmation,
    raw_json: bool,
) -> CliResult<()> {
    confirm_accept(invitation_id, confirmation)?;

    let (client, _path) = load_session_client()?;
    let invitation_urn = InvitationUrn::from(build_invitation_urn(invitation_id));
    let value = client
        .accept_invitation(&invitation_urn, shared_secret)
        .await?;
    print_invitation_done(&value, "Invitation accepted", &invitation_urn, raw_json)
}

/// Handle `connections withdraw <invitation_id> [--yes] [--json]`.
pub async fn cmd_connections_withdraw(
    invitation_id: &str,
    confirmation: Confirmation,
    raw_json: bool,
) -> CliResult<()> {
    confirm_withdraw(invitation_id, confirmation)?;

    let (client, _path) = load_session_client()?;
    let invitation_urn = InvitationUrn::from(build_invitation_urn(invitation_id));
    let value = client.withdraw_invitation(&invitation_urn).await?;
    print_invitation_done(&value, "Invitation withdrawn", &invitation_urn, raw_json)
}

/// Pretty-print a JSON value to stdout.
fn print_json(value: &Value) -> CliResult<()> {
    let pretty = serde_json::to_string_pretty(value)?;
    println!("{}", pretty);
    Ok(())
}

/// Print a brief human-readable summary of a single invitation view.
///
/// The GraphQL `relationshipsDashInvitationViewsByReceived` response returns
/// `InvitationView` objects with structured text and an embedded
/// `invitation` object carrying the URN and shared secret needed for accept.
fn print_invitation(index: usize, view: &Value) {
    print_invitation_header(index, view);
    let invitation = view.get("invitation");
    let invitation_urn = invitation_str(invitation, "entityUrn");
    let shared_secret = invitation_str(invitation, "sharedSecret");
    let message = invitation_str(invitation, "message");
    let inv_type = invitation_str(invitation, "genericInvitationType");
    let invitation_id = invitation_id_of(invitation_urn);

    if !inv_type.is_empty() {
        println!("    type: {}", inv_type);
    }
    if !message.is_empty() {
        println!("    message: \"{}\"", message);
    }
    if !invitation_id.is_empty() {
        println!("    id: {}  secret: {}", invitation_id, shared_secret);
        println!(
            "    accept: {}",
            accept_command(invitation_id, shared_secret)
        );
    }
}

/// The command that accepts an invitation, as printed under it. It has
/// `--yes`, because the command refuses without it.
pub fn accept_command(invitation_id: &str, shared_secret: &str) -> String {
    format!("connections accept {invitation_id} --secret \"{shared_secret}\" --yes")
}

/// Print the lines a received and a sent invitation share: name, age and
/// headline.
fn print_invitation_header(index: usize, view: &Value) {
    let name = nested_text(view, &["title", "text"]).unwrap_or("(unknown)");
    let headline = nested_text(view, &["subtitle", "text"]).unwrap_or("");
    let sent_time = nested_text(view, &["sentTimeLabel"]).unwrap_or("");

    print!("[{}] {}", index, name);
    if !sent_time.is_empty() {
        print!("  ({})", sent_time);
    }
    println!();
    if !headline.is_empty() {
        println!("    {}", headline);
    }
}

/// Print a sent invitation with the command that withdraws it.
fn print_sent_invitation(index: usize, view: &Value) {
    print_invitation_header(index, view);
    if let Some(invitation_id) = sent_invitation_id(view) {
        println!("    id: {}", invitation_id);
        println!("    withdraw: connections withdraw {}", invitation_id);
    }
}

/// The numeric ID of a sent invitation. Its URN sits directly on the view,
/// not under `invitation` as in the received list.
fn sent_invitation_id(view: &Value) -> Option<&str> {
    nested_text(view, &["invitationUrn"]).map(invitation_id_of)
}

/// The part of an invitation URN after the last colon.
fn invitation_id_of(invitation_urn: &str) -> &str {
    invitation_urn.rsplit(':').next().unwrap_or(invitation_urn)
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

/// Convenience for the `invitation.<key>` field-as-string lookup.
fn invitation_str<'a>(invitation: Option<&'a Value>, key: &str) -> &'a str {
    invitation
        .and_then(|inv| inv.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("")
}

/// Print a brief human-readable summary of a single connection.
fn print_connection(index: usize, conn: &Value) {
    let mini = conn.get("miniProfile");
    let name = connection_full_name(mini);
    let headline = profile_str(mini, "occupation");
    let connected_since = connected_since_label(conn);
    let pub_id = profile_str(mini, "publicIdentifier");

    print!("[{}] {}", index, name);
    if !pub_id.is_empty() {
        print!(" ({})", pub_id);
    }
    println!();
    if !headline.is_empty() {
        println!("    {}", headline);
    }
    if !connected_since.is_empty() {
        println!("    connected since: {}", connected_since);
    }
}

fn connection_full_name(mini: Option<&Value>) -> String {
    let first = profile_str(mini, "firstName");
    let last = profile_str(mini, "lastName");
    if first.is_empty() && last.is_empty() {
        "(unknown)".to_string()
    } else {
        format!("{} {}", first, last).trim().to_string()
    }
}

fn connected_since_label(conn: &Value) -> String {
    conn.get("createdAt")
        .and_then(|c| c.as_u64())
        .and_then(|millis| {
            let secs = (millis / 1000) as i64;
            chrono::DateTime::from_timestamp(secs, 0).map(|dt| dt.format("%Y-%m-%d").to_string())
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full page of 40 connections; every tenth works at Acme.
    fn full_page() -> Vec<Value> {
        (1..=40)
            .map(|n| {
                let employer = if n % 10 == 0 { "Acme" } else { "Other" };
                serde_json::json!({"miniProfile": {"firstName": "Kim", "occupation": employer}})
            })
            .collect()
    }

    fn row_numbers(elements: &[Value], start: u32, keyword: Option<&str>) -> Vec<usize> {
        numbered_matches(elements, start, keyword)
            .into_iter()
            .map(|(number, _)| number)
            .collect()
    }

    /// As `connections list --all` reads them: 40, 40 and 20.
    #[test]
    fn row_numbers_go_on_from_page_to_page_without_a_gap() {
        let page = full_page();
        let numbers = [
            row_numbers(&page, 0, None),
            row_numbers(&page, 40, None),
            row_numbers(&page[..20], 80, None),
        ]
        .concat();
        assert_eq!(numbers, (1..=100).collect::<Vec<_>>());
    }

    #[test]
    fn a_keyword_leaves_out_rows_but_keeps_their_numbers() {
        let page = full_page();
        assert_eq!(row_numbers(&page, 0, Some("acme")), [10, 20, 30, 40]);
        assert_eq!(row_numbers(&page, 40, Some("acme")), [50, 60, 70, 80]);
        assert!(row_numbers(&page, 0, Some("nobody")).is_empty());
    }

    #[test]
    fn batch_parser_strips_blanks_and_comments() {
        let raw = "\
# This is a comment
slug-one
   slug-two

# another comment
urn:li:fsd_profile:ACoAAA111
\t

slug-three
";
        let parsed = parse_batch_targets(raw);
        assert_eq!(
            parsed,
            vec![
                "slug-one".to_string(),
                "slug-two".to_string(),
                "urn:li:fsd_profile:ACoAAA111".to_string(),
                "slug-three".to_string(),
            ]
        );
    }

    #[test]
    fn sent_invitation_id_round_trips_to_the_urn() {
        // Shape of the 30-12-2026 answer, made-up values.
        let view = serde_json::json!({
            "cardActionTarget": "https://www.linkedin.com/in/jane-doe",
            "invitationUrn": "urn:li:fsd_invitation:7000000000000000001",
            "sentTimeLabel": "Sent 1 week ago",
            "subtitle": {"text": "Engineer"},
            "title": {"text": "Jane Doe"}
        });
        let id = sent_invitation_id(&view).unwrap();
        assert_eq!(id, "7000000000000000001");
        assert_eq!(build_invitation_urn(id), view["invitationUrn"]);
        assert_eq!(sent_invitation_id(&serde_json::json!({})), None);
    }

    /// The message a command refuses with. It must be an input error (exit
    /// code 4), like the older commands that take `--yes`.
    fn refusal<T: std::fmt::Debug>(result: CliResult<T>) -> String {
        let err = result.unwrap_err();
        assert!(matches!(err, CliError::Input(_)), "got {err:?}");
        err.to_string()
    }

    #[test]
    fn invite_without_yes_names_the_person_and_the_note() {
        assert_eq!(
            refusal(confirm_invite("jane-doe", None, Confirmation::Missing)),
            "this will send a REAL CONNECTION REQUEST to jane-doe without a note. \
             Pass --yes to confirm."
        );
        assert_eq!(
            refusal(confirm_invite(
                "jane-doe",
                Some("Hi Jane"),
                Confirmation::Missing
            )),
            "this will send a REAL CONNECTION REQUEST to jane-doe with the note \"Hi Jane\". \
             Pass --yes to confirm."
        );
        assert!(confirm_invite("jane-doe", None, Confirmation::Given).is_ok());
    }

    #[test]
    fn invite_batch_without_yes_says_how_many_invitations_it_would_send() {
        let list = "# meetup\njane-doe\n\njohn-roe\nurn:li:fsd_profile:ACoAAA111\n";
        assert_eq!(
            refusal(confirmed_batch_targets(
                list,
                Some("Hi"),
                Confirmation::Missing
            )),
            "this will send 3 REAL CONNECTION REQUESTS \
             (jane-doe, john-roe, urn:li:fsd_profile:ACoAAA111) with the note \"Hi\". \
             Pass --yes to confirm."
        );
        assert_eq!(
            refusal(confirmed_batch_targets(
                "jane-doe",
                None,
                Confirmation::Missing
            )),
            "this will send 1 REAL CONNECTION REQUEST (jane-doe) without a note. \
             Pass --yes to confirm."
        );
        assert_eq!(
            confirmed_batch_targets(list, None, Confirmation::Given)
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn invite_batch_refuses_an_empty_list_with_and_without_yes() {
        for confirmation in [Confirmation::Given, Confirmation::Missing] {
            assert_eq!(
                confirmed_batch_targets("# nobody\n\n", None, confirmation)
                    .unwrap_err()
                    .to_string(),
                "no targets in input (every line was blank or a comment)"
            );
        }
    }

    #[test]
    fn accept_and_withdraw_without_yes_name_the_invitation() {
        assert_eq!(
            refusal(confirm_accept("7000000000000000001", Confirmation::Missing)),
            "this will accept the invitation 7000000000000000001 and connect you with its \
             sender. Pass --yes to confirm."
        );
        assert_eq!(
            refusal(confirm_withdraw(
                "7000000000000000001",
                Confirmation::Missing
            )),
            "this will withdraw your invitation 7000000000000000001, which can't be undone. \
             Pass --yes to confirm."
        );
        assert!(confirm_accept("7000000000000000001", Confirmation::Given).is_ok());
        assert!(confirm_withdraw("7000000000000000001", Confirmation::Given).is_ok());
    }

    #[test]
    fn batch_parser_returns_empty_for_all_comments() {
        let raw = "# only comments\n# and blanks\n\n   \n";
        assert!(parse_batch_targets(raw).is_empty());
    }
}
