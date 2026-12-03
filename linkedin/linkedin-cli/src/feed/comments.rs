//! `feed comments`, `feed view-comment` and `feed replies` commands.

use linkedin_api::client::{next_reply_cursor, LinkedInClient};
use linkedin_api::urn::CommentRef;
use serde_json::{json, Value};

use crate::error::{CliError, CliResult};
use crate::session::load_session_client;

use super::cache::cached_feed_element;
use super::helpers::{print_json, unwrap_update_v2};

pub async fn cmd_feed_comments(index: usize, count: u32, raw_json: bool) -> CliResult<()> {
    let element = cached_feed_element(index)?;
    let social_detail_urn = linkedin_api::urn::SocialDetailUrn::from(social_detail_urn(&element)?);

    let (client, _path) = load_session_client()?;
    let value = client.get_comments(&social_detail_urn, 0, count).await?;

    if raw_json {
        return print_json(&value);
    }

    let elements = value
        .get("elements")
        .and_then(|e| e.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[]);
    if elements.is_empty() {
        println!("(no comments)");
        return Ok(());
    }

    println!("Comments on post [{}]:", index);
    println!("---");
    for (i, comment) in elements.iter().enumerate() {
        print_comment(i + 1, comment);
    }
    Ok(())
}

pub async fn cmd_feed_view_comment(reference: &str, raw_json: bool) -> CliResult<()> {
    let comment = parse_comment_ref(reference)?;

    let (client, _path) = load_session_client()?;
    let value = client.get_single_comment(&comment).await?;

    if raw_json {
        return print_json(&value);
    }

    match first_element(&value) {
        Some(element) => print_comment(1, element),
        None => println!("(comment not found: {})", comment.comment_urn()),
    }
    Ok(())
}

/// Replies fetched per request. The live check on 03-12-2026 used 10.
const REPLY_PAGE_SIZE: u32 = 10;

pub async fn cmd_feed_replies(reference: &str, count: u32, raw_json: bool) -> CliResult<()> {
    let comment = parse_comment_ref(reference)?;

    let (client, _path) = load_session_client()?;
    let (replies, next_cursor) = fetch_replies(&client, &comment, count).await?;

    if raw_json {
        return print_json(&json!({ "elements": replies, "nextCursor": next_cursor }));
    }
    if replies.is_empty() {
        println!("(no replies)");
        return Ok(());
    }
    println!("Replies to {}:", comment.comment_urn());
    println!("---");
    for (i, reply) in replies.iter().enumerate() {
        print_comment(i + 1, reply);
    }
    if next_cursor.is_some() {
        println!("(more replies exist; raise --count to see them)");
    }
    Ok(())
}

/// Page through replies oldest first, one request at a time, until `count`
/// replies are collected or LinkedIn reports no next page. Returns the
/// replies and the cursor for whatever is left.
async fn fetch_replies(
    client: &LinkedInClient,
    comment: &CommentRef,
    count: u32,
) -> CliResult<(Vec<Value>, Option<String>)> {
    let mut replies = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let remaining = count.saturating_sub(replies.len() as u32);
        if remaining == 0 {
            return Ok((replies, cursor));
        }
        let page_size = remaining.min(REPLY_PAGE_SIZE);
        let mut page = client
            .get_comment_replies(comment, page_size, cursor.as_deref())
            .await?;
        cursor = next_reply_cursor(&page).map(str::to_string);
        let elements = take_elements(&mut page);
        let page_was_empty = elements.is_empty();
        replies.extend(elements.into_iter().take(remaining as usize));
        if cursor.is_none() || page_was_empty {
            return Ok((replies, cursor));
        }
    }
}

fn take_elements(page: &mut Value) -> Vec<Value> {
    match page.get_mut("elements").map(Value::take) {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    }
}

fn parse_comment_ref(reference: &str) -> CliResult<CommentRef> {
    CommentRef::parse(reference).ok_or_else(|| {
        CliError::Input(format!(
            "not a comment URN or comment link: {reference:?} \
             (expected urn:li:fsd_comment:(...), urn:li:comment:(...), \
             or a URL with a commentUrn parameter)"
        ))
    })
}

fn first_element(value: &Value) -> Option<&Value> {
    value.get("elements")?.as_array()?.first()
}

fn social_detail_urn(element: &Value) -> CliResult<String> {
    let update = unwrap_update_v2(element);
    update
        .get("socialDetail")
        .and_then(|sd| sd.get("dashEntityUrn").or_else(|| sd.get("entityUrn")))
        .and_then(|u| u.as_str())
        .map(str::to_string)
        .ok_or_else(|| CliError::Other("feed item has no socialDetail URN".to_string()))
}

fn print_comment(index: usize, comment: &Value) {
    let commenter = comment_author(comment);
    let text = comment_text(comment);
    let likes = comment
        .get("socialDetail")
        .and_then(|sd| sd.get("totalSocialActivityCounts"))
        .and_then(|c| c.get("numLikes"))
        .and_then(|n| n.as_u64())
        .unwrap_or(0);
    println!("[{}] {}", index, commenter);
    println!("    {}", text);
    if likes > 0 {
        println!("    likes: {}", likes);
    }
    println!();
}

fn comment_author(comment: &Value) -> &str {
    comment
        .get("commenter")
        .and_then(|c| {
            c.get("title")
                .and_then(|t| t.get("text"))
                .and_then(|v| v.as_str())
                .or_else(|| c.get("accessibilityText").and_then(|v| v.as_str()))
        })
        .unwrap_or("(unknown)")
}

fn comment_text(comment: &Value) -> &str {
    comment
        .get("commentary")
        .and_then(|c| {
            c.get("text").and_then(|t| {
                t.as_str()
                    .or_else(|| t.get("text").and_then(|v| v.as_str()))
            })
        })
        .unwrap_or("")
}
