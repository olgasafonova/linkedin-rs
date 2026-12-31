use serde_json::Value;

use linkedin_api::models::SearchResponse;
use linkedin_api::urn::{extract_activity_urn, ActivityUrn};

use crate::connections::{cmd_connections_invite, confirm_invite};
use crate::error::{CliError, CliResult};
use crate::list_cache::{row_by_number, with_list_start};
use crate::profile::{cmd_profile_view, ProfileOutput};
use crate::session::load_session_client;
use crate::util::{print_paging_header, require_yes, truncate_with_ellipsis, Confirmation};

/// Handle `search people <keywords> [--count N] [--start N] [--json]`.
///
/// Loads the session, calls the Voyager GraphQL `searchDashClustersByAll`
/// endpoint and prints the results.
pub async fn cmd_search_people(
    keywords: &str,
    start: u32,
    count: u32,
    raw_json: bool,
) -> CliResult<()> {
    let (client, _path) = load_session_client()?;

    let value = client.search_people(keywords, start, count).await?;

    if let Err(e) = save_search_cache("people", &value, start) {
        eprintln!("warning: failed to cache search results: {e}");
    }

    if raw_json {
        return print_json(&value);
    }

    let resp = parse_search_response(&value)?;
    print_search_header(&resp, &format!("Search results for '{}'", keywords));

    let entities: Vec<&Value> = iter_cluster_items(&resp, "entityResult").collect();
    if entities.is_empty() {
        println!("(no results)");
        return Ok(());
    }
    for (i, entity) in entities.iter().enumerate() {
        print_search_entity(start as usize + i + 1, entity);
        println!();
    }

    Ok(())
}

/// Print a brief human-readable summary of a single search entity result.
///
/// The GraphQL `searchDashClustersByAll` response returns `entityResult`
/// objects with structured text fields rather than the legacy
/// `SearchProfile.miniProfile` format.
fn print_search_entity(index: usize, entity: &Value) {
    let name = text_field(entity, "title").unwrap_or("(unknown)");
    let headline = text_field(entity, "primarySubtitle").unwrap_or("");
    let location = text_field(entity, "secondarySubtitle").unwrap_or("");
    let badge = text_field(entity, "badgeText").unwrap_or("");
    let profile_slug = entity
        .get("navigationUrl")
        .and_then(|v| v.as_str())
        .and_then(profile_slug_from_url)
        .unwrap_or("");

    print!("[{}] {}", index, name);
    if !badge.is_empty() {
        print!(" {}", badge);
    }
    if !profile_slug.is_empty() {
        print!(" ({})", profile_slug);
    }
    println!();

    if !headline.is_empty() {
        println!("    {}", headline);
    }
    if !location.is_empty() {
        println!("    location: {}", location);
    }
}

/// Handle `search jobs <keywords> [--count N] [--start N] [--json]`.
pub async fn cmd_search_jobs(
    keywords: &str,
    start: u32,
    count: u32,
    raw_json: bool,
) -> CliResult<()> {
    let (client, _path) = load_session_client()?;

    let value = client.search_jobs(keywords, start, count).await?;

    if raw_json {
        return print_json(&value);
    }

    let resp = parse_search_response(&value)?;
    print_search_header(&resp, &format!("Job search results for '{}'", keywords));

    let cards: Vec<&Value> = resp
        .elements
        .iter()
        .filter_map(|el| el.get("jobCard").and_then(|jc| jc.get("jobPostingCard")))
        .collect();
    if cards.is_empty() {
        println!("(no results)");
        return Ok(());
    }
    for (i, card) in cards.iter().enumerate() {
        print_job_card(start as usize + i + 1, card);
        println!();
    }

    Ok(())
}

/// Print a brief human-readable summary of a single job search card.
fn print_job_card(index: usize, card: &Value) {
    let title = card
        .get("jobPosting")
        .and_then(|jp| jp.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("(unknown)");
    let company = text_field(card, "primaryDescription").unwrap_or("");
    let location = text_field(card, "secondaryDescription").unwrap_or("");
    let job_url = card
        .get("cardActionV2")
        .and_then(|a| a.get("navigationAction"))
        .and_then(|na| na.get("actionTarget"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    println!("[{}] {}", index, title);
    if !company.is_empty() {
        println!("    company: {}", company);
    }
    if !location.is_empty() {
        println!("    location: {}", location);
    }
    if let Some(path) = job_url.strip_prefix("https://www.linkedin.com") {
        let clean = path.split('?').next().unwrap_or(path);
        println!("    url: {}", clean);
    }
}

fn search_cache_path(kind: &str) -> CliResult<std::path::PathBuf> {
    let data_dir = dirs::data_dir()
        .ok_or_else(|| CliError::Other("could not determine data directory".to_string()))?;
    Ok(data_dir
        .join("linkedin")
        .join(format!("last_search_{}.json", kind)))
}

/// Save a search page together with the `--start` it was fetched with.
fn save_search_cache(kind: &str, value: &Value, start: u32) -> CliResult<()> {
    let path = search_cache_path(kind)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| CliError::Other(format!("failed to create cache dir: {e}")))?;
    }
    let json = serde_json::to_string(&with_list_start(value, start))
        .map_err(|e| CliError::Other(format!("failed to serialize search cache: {e}")))?;
    std::fs::write(&path, json)
        .map_err(|e| CliError::Other(format!("failed to write search cache: {e}")))?;
    Ok(())
}

fn load_search_cache(kind: &str) -> CliResult<Value> {
    let path = search_cache_path(kind)?;
    let data = std::fs::read_to_string(&path)
        .map_err(|_| format!("no cached {} search. Run `search {}` first.", kind, kind))?;
    serde_json::from_str(&data)
        .map_err(|e| CliError::Other(format!("failed to parse search cache: {e}")))
}

/// Pretty-print a JSON value to stdout.
fn print_json(value: &Value) -> CliResult<()> {
    let pretty = serde_json::to_string_pretty(value)?;
    println!("{}", pretty);
    Ok(())
}

/// Decode a raw search payload into the typed envelope.
fn parse_search_response(value: &Value) -> CliResult<SearchResponse> {
    serde_json::from_value(value.clone())
        .map_err(|e| CliError::Other(format!("failed to parse search response: {e}")))
}

/// Print the standard "label … --- " header used by every search command.
fn print_search_header(resp: &SearchResponse, label: &str) {
    if let Some(ref paging) = resp.paging {
        print_paging_header(label, paging);
    }
    println!("---");
}

/// Iterate over all `item.<kind>` values across every cluster's `items`
/// array. Skips wrappers that don't carry the requested kind, so the
/// resulting index lines up with what users see in the printed list.
fn iter_cluster_items<'a>(
    resp: &'a SearchResponse,
    kind: &'a str,
) -> impl Iterator<Item = &'a Value> + 'a {
    resp.elements
        .iter()
        .flat_map(|cluster| {
            cluster
                .get("items")
                .and_then(|v| v.as_array())
                .map(|a| a.as_slice())
                .unwrap_or(&[])
                .iter()
        })
        .filter_map(move |wrapper| wrapper.get("item").and_then(|i| i.get(kind)))
}

/// Find the `item_kind` item of a cached search page that was listed as `[index]`.
fn search_item_at(cache: &Value, item_kind: &str, index: usize, list: &str) -> CliResult<Value> {
    let resp = parse_search_response(cache)?;
    let items: Vec<&Value> = iter_cluster_items(&resp, item_kind).collect();
    row_by_number(cache, &items, index, list).map(|item| (*item).clone())
}

/// Activity URN of the post that was listed as `[index]` in a cached posts
/// search. Refuses to react to it without `--yes`.
fn confirmed_post_urn(
    cache: &Value,
    index: usize,
    reaction: &str,
    confirmation: Confirmation,
) -> CliResult<ActivityUrn> {
    let sfu = search_item_at(cache, "searchFeedUpdate", index, "posts search")?;
    let update = sfu.get("update").unwrap_or(&sfu);
    let urn = activity_urn_from_update(update)
        .ok_or_else(|| CliError::Other(format!("search result {} has no activity URN", index)))?;
    require_yes(
        confirmation,
        &format!(
            "place a REAL {reaction} reaction on the post by {} ({urn}), visible to its author",
            post_author(update)
        ),
    )?;
    Ok(ActivityUrn::from(urn))
}

/// Name of the member or page that wrote a post.
fn post_author(update: &Value) -> &str {
    update
        .get("actor")
        .and_then(|actor| text_field(actor, "name"))
        .unwrap_or("(unknown)")
}

/// Extract an activity URN (`urn:li:activity:N`) from an update value.
/// Tries `metadata.backendUrn`, then `entityUrn`, then `socialDetail.entityUrn`.
fn activity_urn_from_update(update: &Value) -> Option<String> {
    let from_metadata = update
        .get("metadata")
        .and_then(|m| m.get("backendUrn"))
        .and_then(|u| u.as_str())
        .and_then(coerce_activity_urn);
    let from_entity = update
        .get("entityUrn")
        .and_then(|u| u.as_str())
        .and_then(extract_activity_urn);
    let from_social = update
        .get("socialDetail")
        .and_then(|sd| sd.get("entityUrn"))
        .and_then(|u| u.as_str())
        .and_then(extract_activity_urn);
    from_metadata.or(from_entity).or(from_social)
}

/// Pass-through for `urn:li:activity:*` strings; otherwise delegate to
/// `extract_activity_urn` which handles `urn:li:fs_updateV2:*` etc.
fn coerce_activity_urn(s: &str) -> Option<String> {
    if s.starts_with("urn:li:activity:") {
        Some(s.to_string())
    } else {
        extract_activity_urn(s)
    }
}

/// Profile slug of the person who was listed as `[index]` in the last people search.
fn resolve_search_person_slug(index: usize) -> CliResult<String> {
    let cache = load_search_cache("people")?;
    let entity = search_item_at(&cache, "entityResult", index, "people search")?;
    entity
        .get("navigationUrl")
        .and_then(|v| v.as_str())
        .and_then(profile_slug_from_url)
        .map(str::to_string)
        .ok_or_else(|| CliError::Other(format!("search result {} has no profile URL", index)))
}

/// Strip the "/in/" prefix and trailing query string from a navigation URL.
fn profile_slug_from_url(url: &str) -> Option<&str> {
    url.strip_prefix("https://www.linkedin.com/in/")
        .map(|rest| rest.split('?').next().unwrap_or(rest))
}

/// Read a `<key>.text` string field, the standard shape used by GraphQL
/// search responses for display strings.
fn text_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(|t| t.get("text"))
        .and_then(|v| v.as_str())
}

/// Handle `search posts <keywords> [--count N] [--start N] [--json]`.
pub async fn cmd_search_posts(
    keywords: &str,
    start: u32,
    count: u32,
    raw_json: bool,
) -> CliResult<()> {
    let (client, _path) = load_session_client()?;

    let value = client.search_content(keywords, start, count).await?;

    if let Err(e) = save_search_cache("posts", &value, start) {
        eprintln!("warning: failed to cache search results: {e}");
    }

    if raw_json {
        return print_json(&value);
    }

    let resp = parse_search_response(&value)?;
    print_search_header(&resp, &format!("Post results for '{}'", keywords));

    let posts: Vec<&Value> = iter_cluster_items(&resp, "searchFeedUpdate").collect();
    if posts.is_empty() {
        println!("(no results)");
        return Ok(());
    }
    for (i, sfu) in posts.iter().enumerate() {
        print_search_content(start as usize + i + 1, sfu);
        println!();
    }

    Ok(())
}

/// Handle `search react <index> [--type LIKE] [--yes] [--json]`.
pub async fn cmd_search_react(
    index: usize,
    reaction_type: &str,
    confirmation: Confirmation,
    raw_json: bool,
) -> CliResult<()> {
    let rt_upper = reaction_type.to_uppercase();
    let cache = load_search_cache("posts")?;
    let activity_urn = confirmed_post_urn(&cache, index, &rt_upper, confirmation)?;
    let (client, _path) = load_session_client()?;

    eprintln!("Reacting to {} with {}...", activity_urn, rt_upper);
    let result = client.react_to_post(&activity_urn, &rt_upper).await?;

    if raw_json {
        print_json(&result)?;
    } else {
        println!("Reacted with {} to search result [{}]", rt_upper, index);
    }
    Ok(())
}

/// Handle `search view <index> [--json]`.
pub async fn cmd_search_view(index: usize, raw_json: bool) -> CliResult<()> {
    let slug = resolve_search_person_slug(index)?;
    eprintln!("Loading profile '{}'...", slug);
    cmd_profile_view(&slug, ProfileOutput::from_json_flag(raw_json)).await
}

/// Handle `search invite <index> [--message ...] [--yes] [--json]`.
///
/// Sends a connection invitation to the Nth person in the most recent
/// `search people` results. Pulls the entity URN out of the cached search
/// response so the request never has to resolve a slug — bypasses the
/// flaky GraphQL profile resolver entirely. Falls back to slug-based
/// invite if the cached entry doesn't carry a usable URN (older cache
/// shapes, or LinkedIn omitting the field for a particular result).
pub async fn cmd_search_invite(
    index: usize,
    message: Option<&str>,
    confirmation: Confirmation,
    raw_json: bool,
) -> CliResult<()> {
    let cache = load_search_cache("people")?;
    let target = confirmed_person_target(&cache, index, message, confirmation)?;
    eprintln!(
        "Inviting {} via cached search result #{}",
        target.label(),
        index
    );
    cmd_connections_invite(&target.invite_arg(), message, confirmation, raw_json).await
}

/// Resolved target for a cached search result.
struct SearchPersonTarget {
    urn: Option<String>,
    slug: Option<String>,
    name: Option<String>,
}

impl SearchPersonTarget {
    fn invite_arg(&self) -> String {
        self.urn
            .clone()
            .or_else(|| self.slug.clone())
            .expect("SearchPersonTarget must have either urn or slug")
    }

    fn label(&self) -> String {
        match (&self.name, &self.slug) {
            (Some(n), Some(s)) => format!("{} ({})", n, s),
            (Some(n), None) => n.clone(),
            (None, Some(s)) => s.clone(),
            (None, None) => self.urn.clone().unwrap_or_default(),
        }
    }
}

/// The person who was listed as `[index]` in a cached people search. Refuses
/// to invite them without `--yes`.
fn confirmed_person_target(
    cache: &Value,
    index: usize,
    message: Option<&str>,
    confirmation: Confirmation,
) -> CliResult<SearchPersonTarget> {
    let target = search_person_target_at(cache, index)?;
    confirm_invite(&target.label(), message, confirmation)?;
    Ok(target)
}

fn search_person_target_at(cache: &Value, index: usize) -> CliResult<SearchPersonTarget> {
    let entity = search_item_at(cache, "entityResult", index, "people search")?;
    let urn = profile_urn_from_entity(&entity);
    let slug = entity
        .get("navigationUrl")
        .and_then(|v| v.as_str())
        .and_then(profile_slug_from_url)
        .map(str::to_string);
    let name = text_field(&entity, "title").map(str::to_string);

    if urn.is_none() && slug.is_none() {
        return Err(CliError::Other(format!(
            "search result {} has neither entityUrn nor navigationUrl",
            index
        )));
    }

    Ok(SearchPersonTarget { urn, slug, name })
}

/// Pull a `urn:li:fsd_profile:*` URN from an entity. Prefers `entityUrn`,
/// falls back to `trackingUrn`.
fn profile_urn_from_entity(entity: &Value) -> Option<String> {
    let take = |key: &str| {
        entity
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| s.starts_with("urn:li:fsd_profile:"))
            .map(|s| s.to_string())
    };
    take("entityUrn").or_else(|| take("trackingUrn"))
}

/// Print a human-readable summary of a content search result.
fn print_search_content(index: usize, sfu: &Value) {
    let update = sfu.get("update").unwrap_or(sfu);
    let commentary = update
        .get("commentary")
        .and_then(|c| c.get("text"))
        .and_then(|t| t.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("");
    let commentary_display = truncate_with_ellipsis(commentary, 200);
    let (likes, comments) = social_counts(update);
    let activity_urn = activity_urn_from_update(update).unwrap_or_default();
    let permalink = sfu.get("permalink").and_then(|p| p.as_str()).unwrap_or("");

    println!("[{}] {}", index, post_author(update));
    if !commentary_display.is_empty() {
        println!("    {}", commentary_display);
    }
    println!("    likes: {}  comments: {}", likes, comments);
    if !activity_urn.is_empty() {
        let activity_id = activity_urn
            .strip_prefix("urn:li:activity:")
            .unwrap_or(&activity_urn);
        println!(
            "    https://www.linkedin.com/feed/update/urn:li:activity:{}",
            activity_id
        );
        println!("    URN: {}", activity_urn);
    } else if !permalink.is_empty() {
        println!("    {}", permalink);
    }
}

fn social_counts(update: &Value) -> (u64, u64) {
    let counts = update
        .get("socialDetail")
        .and_then(|s| s.get("totalSocialActivityCounts"));
    let likes = counts
        .and_then(|c| c.get("numLikes"))
        .and_then(|n| n.as_u64())
        .unwrap_or(0);
    let comments = counts
        .and_then(|c| c.get("numComments"))
        .and_then(|n| n.as_u64())
        .unwrap_or(0);
    (likes, comments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_target_prefers_entity_urn() {
        let target = SearchPersonTarget {
            urn: Some("urn:li:fsd_profile:ACoAAA111".to_string()),
            slug: Some("jane-doe".to_string()),
            name: Some("Jane Doe".to_string()),
        };
        assert_eq!(target.invite_arg(), "urn:li:fsd_profile:ACoAAA111");
        assert_eq!(target.label(), "Jane Doe (jane-doe)");
    }

    #[test]
    fn search_target_falls_back_to_slug() {
        let target = SearchPersonTarget {
            urn: None,
            slug: Some("jane-doe".to_string()),
            name: Some("Jane Doe".to_string()),
        };
        assert_eq!(target.invite_arg(), "jane-doe");
    }

    #[test]
    fn search_target_label_with_only_slug() {
        let target = SearchPersonTarget {
            urn: None,
            slug: Some("jane-doe".to_string()),
            name: None,
        };
        assert_eq!(target.label(), "jane-doe");
    }

    /// A cached search page with one result, listed as `[6]`.
    fn cache_with(item_kind: &str, item: Value) -> Value {
        let response = json!({"elements": [{"items": [{"item": {item_kind: item}}]}]});
        with_list_start(&response, 5)
    }

    /// The message a command refuses with. It must be an input error (exit
    /// code 4), like the older commands that take `--yes`.
    fn refusal<T>(result: CliResult<T>) -> String {
        let Err(err) = result else {
            panic!("the command was not refused");
        };
        assert!(matches!(err, CliError::Input(_)), "got {err:?}");
        err.to_string()
    }

    #[test]
    fn search_invite_without_yes_names_the_person() {
        let cache = cache_with(
            "entityResult",
            json!({
                "entityUrn": "urn:li:fsd_profile:ACoAAA111",
                "navigationUrl": "https://www.linkedin.com/in/jane-doe?trk=x",
                "title": {"text": "Jane Doe"}
            }),
        );
        assert_eq!(
            refusal(confirmed_person_target(
                &cache,
                6,
                Some("Hi Jane"),
                Confirmation::Missing
            )),
            "this will send a REAL CONNECTION REQUEST to Jane Doe (jane-doe) with the note \
             \"Hi Jane\". Pass --yes to confirm."
        );
        let target = confirmed_person_target(&cache, 6, None, Confirmation::Given).unwrap();
        assert_eq!(target.invite_arg(), "urn:li:fsd_profile:ACoAAA111");
    }

    #[test]
    fn search_react_without_yes_names_the_author_and_the_post() {
        let cache = cache_with(
            "searchFeedUpdate",
            json!({"update": {
                "actor": {"name": {"text": "Jane Doe"}},
                "metadata": {"backendUrn": "urn:li:activity:7000000000000000001"}
            }}),
        );
        assert_eq!(
            refusal(confirmed_post_urn(
                &cache,
                6,
                "PRAISE",
                Confirmation::Missing
            )),
            "this will place a REAL PRAISE reaction on the post by Jane Doe \
             (urn:li:activity:7000000000000000001), visible to its author. \
             Pass --yes to confirm."
        );
        let urn = confirmed_post_urn(&cache, 6, "PRAISE", Confirmation::Given).unwrap();
        assert_eq!(urn.to_string(), "urn:li:activity:7000000000000000001");
    }

    /// A wrong number is reported as such, not as a missing `--yes`.
    #[test]
    fn search_actions_check_the_number_before_yes() {
        let people = cache_with("entityResult", json!({}));
        let posts = cache_with("searchFeedUpdate", json!({}));
        for confirmation in [Confirmation::Given, Confirmation::Missing] {
            assert_eq!(
                refusal(confirmed_person_target(&people, 1, None, confirmation)),
                "number 1 is out of range (last people search shows 6 to 6)"
            );
            assert_eq!(
                refusal(confirmed_post_urn(&posts, 1, "LIKE", confirmation)),
                "number 1 is out of range (last posts search shows 6 to 6)"
            );
        }
    }

    /// The reported case: after `search people --start 5`, 6 took person 11.
    #[test]
    fn search_number_from_a_later_page_picks_the_result_that_shows_it() {
        for (item_kind, list) in [
            ("entityResult", "people search"),
            ("searchFeedUpdate", "posts search"),
        ] {
            let items: Vec<Value> = (6..=15)
                .map(|n| json!({"item": {item_kind: {"id": n}}}))
                .collect();
            // Two clusters: numbering runs on from one to the next.
            let (first, second) = items.split_at(4);
            let response = json!({"elements": [{"items": first}, {"items": second}]});
            let cache = with_list_start(&response, 5);

            for number in [6, 10, 15] {
                let item = search_item_at(&cache, item_kind, number, list).unwrap();
                assert_eq!(item["id"], number);
            }
            for number in [0, 1, 5, 16] {
                let err = search_item_at(&cache, item_kind, number, list).unwrap_err();
                assert_eq!(
                    err.to_string(),
                    format!("number {number} is out of range (last {list} shows 6 to 15)")
                );
            }
        }
    }
}
