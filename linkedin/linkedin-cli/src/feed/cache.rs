//! On-disk feed cache used by `feed read` / `feed react` / `feed comment` /
//! `feed reactions --from-list`.

use crate::error::{CliError, CliResult};
use crate::list_cache::{row_by_number, with_list_start, with_shown_numbers};
use serde_json::Value;

fn feed_cache_path() -> CliResult<std::path::PathBuf> {
    let data_dir = dirs::data_dir()
        .ok_or_else(|| CliError::Other("could not determine data directory".to_string()))?;
    Ok(data_dir.join("linkedin").join("last_feed.json"))
}

/// Copy a feed page for the cache, recording the `--start` it was fetched with
/// and, for a filtered list, the numbers of the posts that were printed.
/// `shown` is `None` when the whole page was printed.
pub(super) fn feed_cache_content(value: &Value, start: u32, shown: Option<&[usize]>) -> Value {
    let cached = with_list_start(value, start);
    match shown {
        Some(numbers) => with_shown_numbers(cached, numbers),
        None => cached,
    }
}

/// Save a feed page as described at [`feed_cache_content`].
pub(super) fn save_feed_cache(value: &Value, start: u32, shown: Option<&[usize]>) -> CliResult<()> {
    let path = feed_cache_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| CliError::Other(format!("failed to create cache dir: {e}")))?;
    }
    let json = serde_json::to_string(&feed_cache_content(value, start, shown))
        .map_err(|e| CliError::Other(format!("failed to serialize feed cache: {e}")))?;
    std::fs::write(&path, json)
        .map_err(|e| CliError::Other(format!("failed to write feed cache: {e}")))?;
    Ok(())
}

pub(super) fn load_feed_cache() -> CliResult<Value> {
    let path = feed_cache_path()?;
    let data = std::fs::read_to_string(&path)
        .map_err(|_| "no cached feed. Run `feed list` or `feed my-posts` first.".to_string())?;
    serde_json::from_str(&data)
        .map_err(|e| CliError::Other(format!("failed to parse feed cache: {e}")))
}

/// Load the cached feed item that was listed as `[number]`. Used by `feed
/// read`, reactions and comments.
pub(super) fn cached_feed_element(number: usize) -> CliResult<Value> {
    feed_element_at(&load_feed_cache()?, number).cloned()
}

/// Find the item of a cached feed page that was listed as `[number]`.
pub(super) fn feed_element_at(cache: &Value, number: usize) -> CliResult<&Value> {
    let elements = cache
        .get("elements")
        .and_then(|e| e.as_array())
        .ok_or_else(|| CliError::Other("cached feed has no elements array".to_string()))?;
    row_by_number(cache, elements, number, "feed list")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn feed_number_from_a_later_page_picks_the_item_that_shows_it() {
        let response = json!({"elements": [{"id": "eleventh"}, {"id": "twelfth"}]});
        let cache = with_list_start(&response, 10);

        assert_eq!(feed_element_at(&cache, 11).unwrap()["id"], "eleventh");
        assert_eq!(feed_element_at(&cache, 12).unwrap()["id"], "twelfth");
        for number in [1, 10, 13] {
            assert_eq!(
                feed_element_at(&cache, number).unwrap_err().to_string(),
                format!("number {number} is out of range (last feed list shows 11 to 12)")
            );
        }
    }
}
