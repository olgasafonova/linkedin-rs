//! `feed list` command.

use serde_json::Value;

use linkedin_api::models::FeedResponse;

use crate::error::{CliError, CliResult};
use crate::session::load_session_client;
use crate::util::{print_paging_header, truncate_with_ellipsis};

use super::cache::save_feed_cache;
use super::helpers::{
    actor_name, commentary_text, field_str, print_json, unwrap_update_v2, SocialCounts,
};
use linkedin_api::feed_extract::extract_media_type_label;

/// Options for `feed list`. Bundles the five-argument call into a struct.
pub struct FeedListOptions<'a> {
    pub start: u32,
    pub count: u32,
    pub author_filter: Option<&'a str>,
    pub keyword_filter: Option<&'a str>,
    pub raw_json: bool,
}

impl FeedListOptions<'_> {
    /// True when a filter decides which posts are printed. `--json` prints the
    /// whole page and ignores the filters.
    fn is_filtered(&self) -> bool {
        !self.raw_json && (self.author_filter.is_some() || self.keyword_filter.is_some())
    }
}

/// A post and the number it is listed under.
type NumberedPost<'a> = (usize, &'a Value);

/// Handle `feed list [--count N] [--start N] [--json]`.
pub async fn cmd_feed_list(opts: FeedListOptions<'_>) -> CliResult<()> {
    let (client, _path) = load_session_client()?;

    let value = client.get_feed(opts.start, opts.count).await?;

    let posts = listed_posts(&value, &opts);
    let shown = shown_numbers(&posts, &opts);
    if let Err(e) = save_feed_cache(&value, opts.start, shown.as_deref()) {
        eprintln!("warning: failed to cache feed: {e}");
    }

    if opts.raw_json {
        return print_json(&value);
    }

    let feed: FeedResponse = serde_json::from_value(value.clone())
        .map_err(|e| CliError::Other(format!("failed to parse feed response: {e}")))?;

    print_feed_list_header(&feed, opts.author_filter, opts.keyword_filter);

    if feed.elements.is_empty() {
        println!("(no feed items)");
        return Ok(());
    }

    if posts.is_empty() {
        println!("(no matching feed items)");
    }
    for (number, post) in posts {
        print_feed_item(number, post);
        println!();
    }
    Ok(())
}

/// The posts of a page that pass the filters, with the numbers they are listed
/// under. Both the printed list and the numbers in the cache come from here.
fn listed_posts<'a>(page: &'a Value, opts: &FeedListOptions<'_>) -> Vec<NumberedPost<'a>> {
    let author_lower = opts.author_filter.map(str::to_lowercase);
    let keyword_lower = opts.keyword_filter.map(str::to_lowercase);
    let first_number = opts.start as usize + 1;
    let posts = page.get("elements").and_then(Value::as_array);
    (first_number..)
        .zip(posts.into_iter().flatten())
        .filter(|(_, post)| {
            feed_item_passes_filters(post, author_lower.as_deref(), keyword_lower.as_deref())
        })
        .collect()
}

/// The numbers to record in the cache: those of the printed posts when a
/// filter is active, `None` when the whole page is printed.
fn shown_numbers(posts: &[NumberedPost<'_>], opts: &FeedListOptions<'_>) -> Option<Vec<usize>> {
    opts.is_filtered()
        .then(|| posts.iter().map(|(number, _)| *number).collect())
}

fn print_feed_list_header(
    feed: &FeedResponse,
    author_filter: Option<&str>,
    keyword_filter: Option<&str>,
) {
    if let Some(ref paging) = feed.paging {
        print_paging_header("Feed updates", paging);
    }
    if let Some(author) = author_filter {
        println!("  filter: author contains \"{}\"", author);
    }
    if let Some(keyword) = keyword_filter {
        println!("  filter: text contains \"{}\"", keyword);
    }
    println!("---");
}

fn feed_item_passes_filters(
    element: &Value,
    author_lower: Option<&str>,
    keyword_lower: Option<&str>,
) -> bool {
    if author_lower.is_none() && keyword_lower.is_none() {
        return true;
    }
    let update = unwrap_update_v2(element);
    matches_lowercase(actor_name(update), author_lower)
        && matches_lowercase(commentary_text(update), keyword_lower)
}

/// True when `needle` is None, or `haystack` contains `needle` (both
/// compared lowercase).
fn matches_lowercase(haystack: &str, needle: Option<&str>) -> bool {
    match needle {
        None => true,
        Some(q) => haystack.to_lowercase().contains(q),
    }
}

/// Print a brief human-readable summary of a single feed item.
fn print_feed_item(index: usize, item: &Value) {
    let update = unwrap_update_v2(item);
    let actor = actor_name(update);
    let commentary_display = truncate_with_ellipsis(commentary_text(update), 120);
    let urn = field_str(item, "entityUrn");
    let SocialCounts {
        likes, comments, ..
    } = SocialCounts::of(update);
    let media_label = extract_media_type_label(update);

    println!("[{}] {} {}", index, actor, urn);
    if !commentary_display.is_empty() {
        println!("    {}", commentary_display);
    }
    if !media_label.is_empty() {
        print!("    [{}]  ", media_label);
    } else {
        print!("    ");
    }
    println!("likes: {}  comments: {}", likes, comments);
}

#[cfg(test)]
mod tests {
    use super::super::cache::{feed_cache_content, feed_element_at};
    use super::*;
    use serde_json::json;

    fn post(id: &str, author: &str, text: &str) -> Value {
        json!({
            "id": id,
            "actor": {"name": {"text": author}},
            "commentary": {"text": {"text": text}},
        })
    }

    /// Posts 11 to 14 of a made-up feed.
    fn page() -> Value {
        json!({"elements": [
            post("eleventh", "Alice Example", "Green tea"),
            post("twelfth", "Bob Example", "Black tea"),
            post("thirteenth", "Alice Example", "Coffee"),
            post("fourteenth", "Carol Example", "Green paint"),
        ]})
    }

    fn options<'a>(author: Option<&'a str>, keyword: Option<&'a str>) -> FeedListOptions<'a> {
        FeedListOptions {
            start: 10,
            count: 4,
            author_filter: author,
            keyword_filter: keyword,
            raw_json: false,
        }
    }

    /// The cache file `feed list` writes for [`page`] with these options.
    fn cache_after(opts: &FeedListOptions<'_>) -> Value {
        let page = page();
        let shown = shown_numbers(&listed_posts(&page, opts), opts);
        feed_cache_content(&page, opts.start, shown.as_deref())
    }

    #[test]
    fn number_from_a_filtered_list_picks_the_post_that_shows_it() {
        let cache = cache_after(&options(Some("alice"), None));
        assert_eq!(feed_element_at(&cache, 11).unwrap()["id"], "eleventh");
        assert_eq!(feed_element_at(&cache, 13).unwrap()["id"], "thirteenth");
    }

    #[test]
    fn number_of_a_hidden_post_is_refused_with_the_shown_numbers() {
        for (author, keyword, shown) in [
            (Some("alice"), None, "shows 11 and 13"),
            (None, Some("GREEN"), "shows 11 and 14"),
            (Some("alice"), Some("green"), "shows 11"),
            (
                Some("nobody"),
                None,
                "was empty: its filter matched nothing",
            ),
        ] {
            let cache = cache_after(&options(author, keyword));
            let err = feed_element_at(&cache, 12).unwrap_err();
            assert!(matches!(err, CliError::Input(_)), "got {err:?}");
            assert_eq!(
                err.to_string(),
                format!("number 12 is out of range (last feed list {shown})")
            );
        }
    }

    #[test]
    fn whole_page_on_screen_keeps_all_numbers_and_adds_no_key() {
        let json_with_filter = FeedListOptions {
            raw_json: true,
            ..options(Some("alice"), None)
        };
        for opts in [options(None, None), json_with_filter] {
            let cache = cache_after(&opts);
            assert!(cache.get("liListShown").is_none());
            assert_eq!(feed_element_at(&cache, 12).unwrap()["id"], "twelfth");
        }
    }
}
