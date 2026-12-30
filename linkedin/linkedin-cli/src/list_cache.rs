//! Row numbers for cached lists (feed, search, notifications).
//!
//! A list shown with `--start 10` numbers its rows from 11, but the cache
//! holds only that page. So the cache file also records where the page starts,
//! and [`row_by_number`] uses that to find the row the user saw.

use serde_json::Value;

use crate::error::{CliError, CliResult};

/// Top-level key added to the cached response. It is written to the cache file
/// only, never to `--json` output.
const LIST_START_KEY: &str = "liListStart";

/// Copy a list response for the cache, recording the `--start` it was fetched with.
pub fn with_list_start(response: &Value, start: u32) -> Value {
    let mut cached = response.clone();
    if let Some(fields) = cached.as_object_mut() {
        fields.insert(LIST_START_KEY.to_string(), Value::from(start));
    }
    cached
}

/// The recorded start of a cached list. A cache written before the start was
/// recorded counts from 0.
fn list_start(cache: &Value) -> usize {
    cache
        .get(LIST_START_KEY)
        .and_then(Value::as_u64)
        .and_then(|start| u32::try_from(start).ok())
        .unwrap_or(0) as usize
}

/// Find the row that was printed as `[number]`.
///
/// `rows` are the rows of `cache` in the order they were printed. `list` names
/// the list in the error message, for example `feed list`.
pub fn row_by_number<'a, T>(
    cache: &Value,
    rows: &'a [T],
    number: usize,
    list: &str,
) -> CliResult<&'a T> {
    let start = list_start(cache);
    number
        .checked_sub(start + 1)
        .and_then(|position| rows.get(position))
        .ok_or_else(|| {
            let shown = if rows.is_empty() {
                "was empty".to_string()
            } else {
                format!("shows {} to {}", start + 1, start + rows.len())
            };
            CliError::Input(format!(
                "number {number} is out of range (last {list} {shown})"
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ROWS: [&str; 3] = ["first", "second", "third"];

    fn refusal(cache: &Value, rows: &[&str], number: usize) -> String {
        let err = row_by_number(cache, rows, number, "feed list").unwrap_err();
        assert!(matches!(err, CliError::Input(_)), "got {err:?}");
        err.to_string()
    }

    #[test]
    fn number_from_a_later_page_picks_the_row_that_shows_it() {
        let cache = with_list_start(&json!({}), 10);
        assert_eq!(
            *row_by_number(&cache, &ROWS, 11, "feed list").unwrap(),
            "first"
        );
        assert_eq!(
            *row_by_number(&cache, &ROWS, 13, "feed list").unwrap(),
            "third"
        );
    }

    #[test]
    fn number_outside_the_page_is_refused_with_the_valid_numbers() {
        let cache = with_list_start(&json!({}), 10);
        for number in [0, 1, 10, 14] {
            assert_eq!(
                refusal(&cache, &ROWS, number),
                format!("number {number} is out of range (last feed list shows 11 to 13)")
            );
        }
    }

    #[test]
    fn cache_without_a_recorded_start_counts_from_one() {
        let cache = json!({"elements": []});
        assert_eq!(
            *row_by_number(&cache, &ROWS, 1, "feed list").unwrap(),
            "first"
        );
        assert_eq!(
            refusal(&cache, &ROWS, 4),
            "number 4 is out of range (last feed list shows 1 to 3)"
        );
    }

    #[test]
    fn empty_page_has_its_own_message() {
        let cache = with_list_start(&json!({}), 10);
        assert_eq!(
            refusal(&cache, &[], 11),
            "number 11 is out of range (last feed list was empty)"
        );
    }

    #[test]
    fn recording_the_start_leaves_the_response_as_it_was() {
        let response = json!({"elements": [1], "paging": {"start": 0}});
        let cached = with_list_start(&response, 10);
        assert_eq!(cached["elements"], response["elements"]);
        assert_eq!(cached["paging"], response["paging"]);
        assert!(response.get(LIST_START_KEY).is_none());
    }
}
