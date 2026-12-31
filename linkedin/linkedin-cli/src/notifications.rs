use linkedin_api::models::NotificationCardsResponse;
use linkedin_api::urn::{extract_activity_urn_from_url, find_fsd_profile_urn};

use crate::error::{CliError, CliResult};
use crate::list_cache::{row_by_number, with_list_start};
use crate::session::load_session_client;
use crate::util::{print_paging_header, truncate_with_ellipsis};

/// Handle `notifications list [--count N] [--start N] [--json]`.
///
/// Loads the session, calls the Voyager GraphQL notifications endpoint
/// (`identityDashNotificationCardsByFilterVanityName`) with pagination
/// params, and prints the results.
pub async fn cmd_notifications_list(start: u32, count: u32, raw_json: bool) -> CliResult<()> {
    let (client, _path) = load_session_client()?;

    let value = client.get_notifications(start, count).await?;

    save_notifications_cache(&value, start)?;

    if raw_json {
        let pretty = serde_json::to_string_pretty(&value)?;
        println!("{}", pretty);
        return Ok(());
    }

    let resp: NotificationCardsResponse = serde_json::from_value(value)
        .map_err(|e| CliError::Other(format!("failed to parse notifications response: {e}")))?;

    if let Some(ref paging) = resp.paging {
        print_paging_header("Notifications", paging);
    }
    println!("---");

    if resp.elements.is_empty() {
        println!("(no notifications)");
        return Ok(());
    }

    for (i, element) in resp.elements.iter().enumerate() {
        let idx = start as usize + i + 1;
        print_notification_card(idx, element);
        println!();
    }

    Ok(())
}

/// Handle `notifications mentions <index> [--json]`.
///
/// Indexes into the most recent `notifications list` cache, extracts the
/// underlying activity URN from `cardAction.actionTarget`, fetches the post
/// body, and lists the members mentioned in it with their profile URNs. See
/// [`collect_post_mentions`] for the two formats a post can carry them in.
pub async fn cmd_notifications_mentions(index: usize, raw_json: bool) -> CliResult<()> {
    let cache = load_notifications_cache()?;
    let card = cached_notification_at(&cache, index)?;
    let activity_urn = linkedin_api::urn::ActivityUrn::from(activity_urn_for_card(card, index)?);

    let (client, _path) = load_session_client()?;
    let post = client
        .get_post(&activity_urn)
        .await
        .map_err(CliError::during(format!(
            "failed to fetch post {activity_urn}"
        )))?;
    let mentions = collect_post_mentions(&post);

    if raw_json {
        return print_mentions_json(activity_urn.as_str(), &mentions);
    }
    print_mentions_report(activity_urn.as_str(), &mentions);
    Ok(())
}

/// Find the cached notification that was listed as `[index]`.
fn cached_notification_at(
    cache: &serde_json::Value,
    index: usize,
) -> CliResult<&serde_json::Value> {
    let elements = cache
        .get("elements")
        .and_then(|e| e.as_array())
        .ok_or_else(|| {
            CliError::Other("cached notifications response has no elements array".to_string())
        })?;
    row_by_number(cache, elements, index, "notifications list")
}

fn activity_urn_for_card(card: &serde_json::Value, index: usize) -> CliResult<String> {
    let action_target = card
        .get("cardAction")
        .and_then(|a| a.get("actionTarget"))
        .and_then(|t| t.as_str())
        .unwrap_or("");
    extract_activity_urn_from_url(action_target).ok_or_else(|| {
        CliError::Other(format!(
            "notification {} has no activity URN in cardAction.actionTarget ({})",
            index, action_target
        ))
    })
}

fn print_mentions_json(activity_urn: &str, mentions: &[serde_json::Value]) -> CliResult<()> {
    let payload = serde_json::json!({
        "activityUrn": activity_urn,
        "mentions": mentions,
    });
    let pretty = serde_json::to_string_pretty(&payload)?;
    println!("{}", pretty);
    Ok(())
}

fn print_mentions_report(activity_urn: &str, mentions: &[serde_json::Value]) {
    if mentions.is_empty() {
        println!("(no mentions found in {})", activity_urn);
        return;
    }
    println!("Mentions in {}:", activity_urn);
    for m in mentions {
        let urn = m.get("urn").and_then(|u| u.as_str()).unwrap_or("(no urn)");
        let name = m.get("text").and_then(|t| t.as_str()).unwrap_or("");
        if name.is_empty() {
            println!("  {}", urn);
        } else {
            println!("  {}  ({})", name, urn);
        }
    }
}

/// List the members mentioned in a post: one JSON object per mention with
/// `urn` and `text` (the name as it stands in the post).
///
/// A post carries its mentions in one of two formats (`re/comments.md`):
///
/// - `attributes`, from the REST feed that `get_post` reads. A mention has
///   `type: "PROFILE_MENTION"` and its URN in `miniProfile.dashEntityUrn`.
/// - `attributesV2`, from GraphQL. No mention has been seen in a real answer
///   yet, so the place of its URN is unverified.
///
/// So any attribute that holds an `fsd_profile` URN counts as a mention,
/// wherever the URN sits in it.
fn collect_post_mentions(post: &serde_json::Value) -> Vec<serde_json::Value> {
    let update = linkedin_api::restli::unwrap_update_v2(post);
    let Some(commentary) = update.get("commentary").and_then(|c| c.get("text")) else {
        return Vec::new();
    };
    let Some((attributes, unit)) = text_attributes(commentary) else {
        return Vec::new();
    };
    let body_text = commentary
        .get("text")
        .and_then(|t| t.as_str())
        .unwrap_or("");

    attributes
        .iter()
        .filter_map(|attribute| {
            let urn = find_fsd_profile_urn(attribute)?;
            let name = attribute_text(body_text, attribute, unit).unwrap_or("");
            Some(serde_json::json!({ "urn": urn, "text": name }))
        })
        .collect()
}

/// What `start` and `length` of a text attribute count. LinkedIn's two
/// formats differ; both were measured on real answers (`re/comments.md`).
#[derive(Clone, Copy)]
enum TextUnit {
    /// Unicode characters, in `attributes`.
    Character,
    /// UTF-16 units, in `attributesV2`: an emoji counts as two or more.
    Utf16,
}

impl TextUnit {
    fn width(self, character: char) -> u64 {
        match self {
            TextUnit::Character => 1,
            TextUnit::Utf16 => character.len_utf16() as u64,
        }
    }

    /// Byte offset of `position` in `text`. `None` past the end of the text
    /// or inside a character.
    fn byte_offset(self, text: &str, position: u64) -> Option<usize> {
        let mut counted = 0;
        for (offset, character) in text.char_indices() {
            if counted >= position {
                return (counted == position).then_some(offset);
            }
            counted += self.width(character);
        }
        (counted == position).then_some(text.len())
    }
}

/// The attributes of a text, with the unit their positions are in.
fn text_attributes(text: &serde_json::Value) -> Option<(&Vec<serde_json::Value>, TextUnit)> {
    let list = |key: &str| text.get(key).and_then(|a| a.as_array());
    list("attributesV2")
        .map(|attributes| (attributes, TextUnit::Utf16))
        .or_else(|| list("attributes").map(|attributes| (attributes, TextUnit::Character)))
}

/// The part of `text` an attribute covers. A missing `start` or `length`
/// counts as 0. `None` when the position isn't in this text.
fn attribute_text<'a>(
    text: &'a str,
    attribute: &serde_json::Value,
    unit: TextUnit,
) -> Option<&'a str> {
    let number = |key: &str| attribute.get(key).and_then(|n| n.as_u64()).unwrap_or(0);
    let start = number("start");
    let end = start.checked_add(number("length"))?;
    text.get(unit.byte_offset(text, start)?..unit.byte_offset(text, end)?)
}

/// Print a brief human-readable summary of a single notification card.
///
/// Notification cards use TextViewModel wrappers for text fields; we extract
/// the inner `text` string from `headline`, `subHeadline`, and `kicker`.
fn print_notification_card(index: usize, card: &serde_json::Value) {
    let unread_marker = if card_is_read(card) { " " } else { "*" };
    let headline = card_text(card, "headline").unwrap_or("(no headline)");

    println!(
        "[{}]{} {}",
        index,
        unread_marker,
        truncate_with_ellipsis(headline, 120)
    );

    if let Some(preview) = content_preview(card) {
        println!("    \"{}\"", preview);
    }
    if let Some(sub) = card_text(card, "subHeadline").filter(|s| !s.is_empty()) {
        println!("    {}", sub);
    }
    let meta = card_meta_line(card);
    if !meta.is_empty() {
        println!("    {}", meta);
    }
    if let Some(url) = card_post_link(card) {
        println!("    {}", url);
    }
}

fn card_is_read(card: &serde_json::Value) -> bool {
    card.get("read").and_then(|r| r.as_bool()).unwrap_or(true)
}

/// Extract the inner string from a TextViewModel-wrapped field.
fn card_text<'a>(card: &'a serde_json::Value, field: &str) -> Option<&'a str> {
    card.get(field)
        .and_then(|h| h.get("text"))
        .and_then(|t| t.as_str())
}

fn content_preview(card: &serde_json::Value) -> Option<String> {
    let text = card
        .get("contentPrimaryText")
        .and_then(|arr| arr.as_array())
        .and_then(|a| a.first())
        .and_then(|t| t.get("text"))
        .and_then(|v| v.as_str())?;
    let first_line = text.lines().next().unwrap_or("");
    if first_line.is_empty() {
        return None;
    }
    Some(truncate_with_ellipsis(first_line, 100))
}

fn card_meta_line(card: &serde_json::Value) -> String {
    let social = card.get("socialActivityCounts");
    let num_likes = social
        .and_then(|s| s.get("numLikes").and_then(|n| n.as_u64()))
        .unwrap_or(0);
    let num_comments = social
        .and_then(|s| s.get("numComments").and_then(|n| n.as_u64()))
        .unwrap_or(0);
    let content_type = card
        .get("contentType")
        .and_then(|c| c.as_str())
        .unwrap_or("");
    let published_at = card
        .get("publishedAt")
        .and_then(|p| p.as_i64())
        .and_then(|millis| {
            chrono::DateTime::from_timestamp(millis / 1000, 0)
                .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
        })
        .unwrap_or_default();

    let mut parts = Vec::new();
    if num_likes > 0 || num_comments > 0 {
        parts.push(format!("likes: {}  comments: {}", num_likes, num_comments));
    }
    if !content_type.is_empty() {
        parts.push(format!("type: {}", content_type));
    }
    if !published_at.is_empty() {
        parts.push(published_at);
    }
    parts.join("  |  ")
}

fn card_post_link(card: &serde_json::Value) -> Option<String> {
    let target = card
        .get("cardAction")
        .and_then(|a| a.get("actionTarget"))
        .and_then(|t| t.as_str())?;
    if target.is_empty() || !target.contains("/feed/") {
        return None;
    }
    Some(format!(
        "https://www.linkedin.com{}",
        target.replace("%3A", ":").replace("%2F", "/")
    ))
}

fn notifications_cache_path() -> CliResult<std::path::PathBuf> {
    let data_dir = dirs::data_dir()
        .ok_or_else(|| CliError::Other("could not determine data directory".to_string()))?;
    Ok(data_dir.join("linkedin").join("last_notifications.json"))
}

/// Save a notifications page together with the `--start` it was fetched with.
fn save_notifications_cache(value: &serde_json::Value, start: u32) -> CliResult<()> {
    let path = notifications_cache_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| CliError::Other(format!("failed to create cache dir: {e}")))?;
    }
    let json = serde_json::to_string(&with_list_start(value, start))
        .map_err(|e| CliError::Other(format!("failed to serialize notifications cache: {e}")))?;
    std::fs::write(&path, json)
        .map_err(|e| CliError::Other(format!("failed to write notifications cache: {e}")))?;
    Ok(())
}

fn load_notifications_cache() -> CliResult<serde_json::Value> {
    let path = notifications_cache_path()?;
    let data = std::fs::read_to_string(&path)
        .map_err(|_| "no cached notifications. Run `notifications list` first.".to_string())?;
    serde_json::from_str(&data)
        .map_err(|e| CliError::Other(format!("failed to parse notifications cache: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn collect_post_mentions_walks_attributesv2_for_fsd_profile_urns() {
        let post = json!({
            "commentary": {
                "text": {
                    "text": "Great work @Alice and @Bob!",
                    "attributesV2": [
                        {
                            "start": 11,
                            "length": 6,
                            "type": {
                                "com.linkedin.pemberly.text.Profile": {
                                    "urn": "urn:li:fsd_profile:ACoAAAAAAAAAAA"
                                }
                            }
                        },
                        {
                            "start": 22,
                            "length": 4,
                            "type": {
                                "com.linkedin.pemberly.text.Profile": {
                                    "urn": "urn:li:fsd_profile:ACoAAABBBBBBBB"
                                }
                            }
                        }
                    ]
                }
            }
        });
        let mentions = collect_post_mentions(&post);
        assert_eq!(mentions.len(), 2);
        assert_eq!(
            mentions[0].get("urn").and_then(|v| v.as_str()),
            Some("urn:li:fsd_profile:ACoAAAAAAAAAAA")
        );
        assert_eq!(
            mentions[0].get("text").and_then(|v| v.as_str()),
            Some("@Alice")
        );
        assert_eq!(
            mentions[1].get("text").and_then(|v| v.as_str()),
            Some("@Bob")
        );
    }

    /// A post with one mention, in the shape of a real REST answer
    /// (`feed/updates`), names and URNs made up.
    fn rest_post(text: &str, start: u64, length: u64) -> serde_json::Value {
        json!({"commentary": {"text": {"text": text, "attributes": [{
            "start": start,
            "length": length,
            "type": "PROFILE_MENTION",
            "miniProfile": {
                "entityUrn": "urn:li:fs_miniProfile:ACoAAA111",
                "dashEntityUrn": "urn:li:fsd_profile:ACoAAA111"
            }
        }]}}})
    }

    /// The same post with `attributesV2`. How a mention names its URN there
    /// has not been seen in a real answer.
    fn graphql_post(text: &str, start: u64, length: u64) -> serde_json::Value {
        json!({"commentary": {"text": {"text": text, "attributesV2": [{
            "start": start,
            "length": length,
            "type": {"MEMBER_MENTION": {"profileUrn": "urn:li:fsd_profile:ACoAAA111"}}
        }]}}})
    }

    #[test]
    fn mention_names_come_out_whole_after_accents_and_emoji() {
        // `attributes` counts characters, `attributesV2` counts UTF-16 units.
        let accent = "Så godt gjort Alice Berg, takk";
        let emoji = "Tak 🎉 til Bob Holm!";
        let emoji_in_name = "Carla Dahl 👩‍🎤 er med";
        let cases = [
            (rest_post(accent, 14, 10), "Alice Berg"),
            (rest_post(emoji, 10, 8), "Bob Holm"),
            (rest_post(emoji_in_name, 0, 14), "Carla Dahl 👩‍🎤"),
            (graphql_post(accent, 14, 10), "Alice Berg"),
            (graphql_post(emoji, 11, 8), "Bob Holm"),
            (graphql_post(emoji_in_name, 0, 16), "Carla Dahl 👩‍🎤"),
        ];
        let names: Vec<_> = cases
            .iter()
            .map(|(post, _)| collect_post_mentions(post)[0]["text"].clone())
            .collect();
        assert_eq!(names, cases.map(|(_, name)| name));
    }

    #[test]
    fn mention_outside_the_text_keeps_the_urn_and_has_no_name() {
        let text = "Hej 🎉";
        let posts = [
            rest_post(text, 4, 2),
            rest_post(text, 99, 1),
            rest_post(text, u64::MAX, u64::MAX),
            graphql_post(text, 4, 3),
            // Position 5 is in the middle of the emoji's two UTF-16 units.
            graphql_post(text, 5, 1),
        ];
        for post in posts {
            assert_eq!(
                collect_post_mentions(&post),
                [json!({"urn": "urn:li:fsd_profile:ACoAAA111", "text": ""})]
            );
        }
    }

    #[test]
    fn collect_post_mentions_returns_empty_when_no_attributes() {
        let post = json!({
            "commentary": { "text": { "text": "Plain post, no mentions" } }
        });
        assert!(collect_post_mentions(&post).is_empty());
    }

    #[test]
    fn notification_number_from_a_later_page_picks_the_card_that_shows_it() {
        let response = json!({"elements": [{"id": "sixth"}, {"id": "seventh"}]});
        let cache = with_list_start(&response, 5);

        assert_eq!(cached_notification_at(&cache, 6).unwrap()["id"], "sixth");
        assert_eq!(cached_notification_at(&cache, 7).unwrap()["id"], "seventh");
        for number in [0, 1, 5, 8] {
            let err = cached_notification_at(&cache, number).unwrap_err();
            assert_eq!(
                err.to_string(),
                format!("number {number} is out of range (last notifications list shows 6 to 7)")
            );
        }
    }
}
