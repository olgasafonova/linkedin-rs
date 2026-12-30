//! CLI-side URN resolution wrappers.
//!
//! The pure URN parsers (`extract_activity_urn`, `extract_activity_urn_from_url`)
//! live in `linkedin_api::urn`. Only resolution logic that depends on the
//! CLI's feed cache stays here.

use crate::error::{CliError, CliResult};
use linkedin_api::urn::ActivityUrn;
use serde_json::Value;

use super::cache::{feed_element_at, load_feed_cache};

// Re-export so sibling modules can keep using `super::urn::*`.
pub(super) use linkedin_api::urn::extract_activity_urn;

/// Resolve a literal URN string or a number from the last feed list to an
/// activity URN. Used by react/unreact/comment. Reads the CLI's cached
/// `last_feed.json` when a number is supplied.
pub(super) fn resolve_post_urn(post_urn_or_number: &str) -> CliResult<ActivityUrn> {
    let Ok(number) = post_urn_or_number.parse::<usize>() else {
        return Ok(ActivityUrn::from(post_urn_or_number));
    };
    listed_post_urn(&load_feed_cache()?, number)
}

/// Activity URN of the cached feed item that was listed as `[number]`.
fn listed_post_urn(cache: &Value, number: usize) -> CliResult<ActivityUrn> {
    let element = feed_element_at(cache, number)?;
    let entity_urn = element
        .get("entityUrn")
        .or_else(|| element.get("urn"))
        .and_then(|u| u.as_str())
        .ok_or_else(|| CliError::Other("feed item has no entityUrn".to_string()))?;
    extract_activity_urn(entity_urn)
        .map(ActivityUrn::from)
        .ok_or_else(|| {
            CliError::Other(format!(
                "could not extract activity URN from: {}",
                entity_urn
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list_cache::with_list_start;
    use serde_json::json;

    #[test]
    fn react_and_comment_target_the_post_that_shows_the_number() {
        let posts: Vec<Value> = (11..=20)
            .map(|n| json!({"entityUrn": format!("urn:li:activity:{n}")}))
            .collect();
        let cache = with_list_start(&json!({"elements": posts}), 10);

        for number in [11, 20] {
            assert_eq!(
                listed_post_urn(&cache, number).unwrap().as_str(),
                format!("urn:li:activity:{number}")
            );
        }
        for number in [1, 10, 21] {
            assert_eq!(
                listed_post_urn(&cache, number).unwrap_err().to_string(),
                format!("number {number} is out of range (last feed list shows 11 to 20)")
            );
        }
    }

    #[test]
    fn a_post_the_filter_hid_is_no_target() {
        let posts: Vec<Value> = (11..=20)
            .map(|n| json!({"entityUrn": format!("urn:li:activity:{n}")}))
            .collect();
        let cache = json!({"liListStart": 10, "liListShown": [13, 17], "elements": posts});

        for number in [13, 17] {
            assert_eq!(
                listed_post_urn(&cache, number).unwrap().as_str(),
                format!("urn:li:activity:{number}")
            );
        }
        for number in [14, 3, 21] {
            assert_eq!(
                listed_post_urn(&cache, number)
                    .map_err(|e| e.to_string())
                    .map(|urn| urn.as_str().to_string()),
                Err(format!(
                    "number {number} is out of range (last feed list shows 13 and 17)"
                ))
            );
        }
    }
}
