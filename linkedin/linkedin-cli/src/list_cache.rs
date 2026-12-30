//! Row numbers for cached lists (feed, search, notifications).
//!
//! A list shown with `--start 10` numbers its rows from 11, but the cache
//! holds only that page. So the cache file also records where the page starts,
//! and [`row_by_number`] uses that to find the row the user saw.
//!
//! A filtered list prints only some rows of the page, with their own numbers.
//! Then the cache file also records which numbers were printed, and
//! [`row_by_number`] refuses the others: the user never saw those rows.

use serde_json::Value;

use crate::error::{CliError, CliResult};

/// Top-level key added to the cached response. It is written to the cache file
/// only, never to `--json` output.
const LIST_START_KEY: &str = "liListStart";

/// Top-level key with the row numbers a filtered list printed. Like
/// [`LIST_START_KEY`] it is written to the cache file only. A list without a
/// filter has no such key: all its rows were printed.
const LIST_SHOWN_KEY: &str = "liListShown";

/// Copy a list response for the cache, recording the `--start` it was fetched with.
pub fn with_list_start(response: &Value, start: u32) -> Value {
    let mut cached = response.clone();
    if let Some(fields) = cached.as_object_mut() {
        fields.insert(LIST_START_KEY.to_string(), Value::from(start));
    }
    cached
}

/// Record in a cached list that only the rows with these `numbers` were printed.
pub fn with_shown_numbers(mut cached: Value, numbers: &[usize]) -> Value {
    if let Some(fields) = cached.as_object_mut() {
        fields.insert(LIST_SHOWN_KEY.to_string(), Value::from(numbers));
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

/// The row numbers a filtered list printed, or `None` when all rows were
/// printed. A cache written before the numbers were recorded gives `None` too.
fn shown_numbers(cache: &Value) -> Option<Vec<usize>> {
    let numbers = cache.get(LIST_SHOWN_KEY)?.as_array()?;
    Some(
        numbers
            .iter()
            .filter_map(Value::as_u64)
            .filter_map(|number| usize::try_from(number).ok())
            .collect(),
    )
}

/// Say which numbers the last list had, for the message that refuses another one.
fn describe_list(start: usize, row_count: usize, shown: Option<&[usize]>) -> String {
    match shown {
        Some([]) => "was empty: its filter matched nothing".to_string(),
        Some(numbers) => format!("shows {}", join_numbers(numbers)),
        None if row_count == 0 => "was empty".to_string(),
        None => format!("shows {} to {}", start + 1, start + row_count),
    }
}

/// Write numbers as people do: `3`, `3 and 7`, `3, 7 and 9`.
fn join_numbers(numbers: &[usize]) -> String {
    let mut words: Vec<String> = numbers.iter().map(usize::to_string).collect();
    match words.pop() {
        Some(last) if !words.is_empty() => format!("{} and {last}", words.join(", ")),
        last => last.unwrap_or_default(),
    }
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
    let shown = shown_numbers(cache);
    let was_printed = shown
        .as_ref()
        .is_none_or(|numbers| numbers.contains(&number));
    number
        .checked_sub(start + 1)
        .filter(|_| was_printed)
        .and_then(|position| rows.get(position))
        .ok_or_else(|| {
            let valid = describe_list(start, rows.len(), shown.as_deref());
            CliError::Input(format!(
                "number {number} is out of range (last {list} {valid})"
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
    fn filtered_list_picks_only_the_rows_it_printed() {
        let cache = with_shown_numbers(with_list_start(&json!({}), 10), &[11, 13]);
        for (number, row) in [(11, "first"), (13, "third")] {
            assert_eq!(
                *row_by_number(&cache, &ROWS, number, "feed list").unwrap(),
                row
            );
        }
        for number in [0, 1, 3, 12, 14] {
            assert_eq!(
                refusal(&cache, &ROWS, number),
                format!("number {number} is out of range (last feed list shows 11 and 13)")
            );
        }
    }

    #[test]
    fn refusal_names_each_number_a_filtered_list_printed() {
        for (shown, text) in [
            (vec![3], "shows 3"),
            (vec![1, 3], "shows 1 and 3"),
            (vec![1, 3, 4], "shows 1, 3 and 4"),
            (vec![], "was empty: its filter matched nothing"),
        ] {
            let cache = with_shown_numbers(with_list_start(&json!({}), 0), &shown);
            assert_eq!(
                refusal(&cache, &ROWS, 2),
                format!("number 2 is out of range (last feed list {text})")
            );
        }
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
