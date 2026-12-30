//! Profile-related API methods on `LinkedInClient`.

use serde_json::Value;

use crate::error::{EndpointOutcome, Error, ProfileResolutionFailure, ResolutionAttempt};
use crate::urn::ProfileUrn;

use super::internal::{check_graphql_errors, graphql_params, restli_encode_string, unwrap_graphql};
use super::{LinkedInClient, BASE_URL};

/// Endpoint labels used in [`ResolutionAttempt`] records. Kept short and
/// stable: they end up in user-visible error messages and in the CLI's
/// `--json` error output, so they double as the locator a reader uses to
/// check which endpoint said what.
const ENDPOINT_MINIPROFILE: &str = "identity/miniprofiles";
const ENDPOINT_REST_PROFILE: &str = "identity/profiles";
const ENDPOINT_GRAPHQL: &str = "graphql:ProfilesByMemberIdentity";
const ENDPOINT_PRELOAD: &str = "preload/custom-invite";

/// A member's vanity URL slug (the `public_id` in profile URLs), typed so
/// the resolver plumbing can't confuse it with a URN or an endpoint label —
/// both of which travel as strings through the same functions. Public API
/// entry points still accept `&str` and wrap at the boundary.
#[derive(Clone, Copy)]
struct Slug<'a>(&'a str);

impl Slug<'_> {
    fn as_str(&self) -> &str {
        self.0
    }
}

impl std::fmt::Display for Slug<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl LinkedInClient {
    /// Fetch a user's full profile by public identifier (vanity URL slug).
    ///
    /// The profile is returned even when LinkedIn reports errors from a
    /// sub-part of it, as it does for the signed-in member's own profile.
    /// That sub-part is then incomplete. See `re/profile_fields.md`.
    pub async fn get_profile(&self, public_id: &str) -> Result<Value, Error> {
        self.profile_query_first(
            public_id,
            "voyagerIdentityDashProfiles.5f50f83f76a1e270603613bdd0fb0252",
            "memberIdentity",
        )
        .await
    }

    /// Visit a profile, registering the view so the target sees it in
    /// "Who Viewed My Profile".
    pub async fn visit_profile(&self, public_id: &str) -> Result<Value, Error> {
        self.profile_query_first(
            public_id,
            "voyagerIdentityDashProfiles.a3de77c32c473719f1c58fae6bff43a5",
            "vanityName",
        )
        .await
    }

    /// Shared GraphQL profile query that takes a single string variable
    /// (`memberIdentity` for plain reads, `vanityName` for visits) and
    /// returns the first element of the resulting collection. The choice
    /// between profile and error is made in [`first_profile`].
    async fn profile_query_first(
        &self,
        public_id: &str,
        query_id: &str,
        var_name: &str,
    ) -> Result<Value, Error> {
        let restli_id = restli_encode_string(public_id);
        let variables = format!("({}:{})", var_name, restli_id);
        let params = graphql_params(&variables, query_id, "ProfilesByMemberIdentity");
        let raw = self
            .graphql_get_partial_until(&params, only_unread_parts_failed)
            .await?;
        first_profile(raw)
    }

    /// Fetch the authenticated user's own profile (`/voyager/api/me`).
    pub async fn get_me(&self) -> Result<Value, Error> {
        self.get("me").await
    }

    /// Return the authenticated user's `fsd_profile` URN, fetching and
    /// caching it from `/me` on first call.
    ///
    /// Also caches the user's own vanity slug off the same response, so the
    /// self-slug check in [`LinkedInClient::resolve_profile_urn`] costs no
    /// extra request once anything in the session has touched `/me`.
    pub async fn my_profile_urn(&self) -> Result<&str, Error> {
        self.profile_urn
            .get_or_try_init(|| async {
                let me = self.get("me").await?;
                self.cache_self_public_id(&me);
                me.get("miniProfile")
                    .and_then(|mp| mp.get("dashEntityUrn"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .ok_or_else(|| Error::Api {
                        status: 0,
                        body: "could not extract miniProfile.dashEntityUrn from /me response"
                            .to_string(),
                        correlation_id: None,
                    })
            })
            .await
            .map(|s| s.as_str())
    }

    /// Return the authenticated user's vanity slug (`publicIdentifier`),
    /// fetching and caching it from `/me` on first call.
    ///
    /// This costs a network request when nothing has populated the cache
    /// yet. [`LinkedInClient::resolve_profile_urn`] consults `/me` only
    /// when the slug is already known to be the caller's own, or on the
    /// failure path after every endpoint has been tried — never as an extra
    /// request on the happy path. Callers that want a definitive self-slug
    /// answer up front can call this explicitly.
    pub async fn my_public_id(&self) -> Result<&str, Error> {
        self.self_public_id
            .get_or_try_init(|| async {
                let me = self.get("me").await?;
                extract_self_public_id(&me).ok_or_else(|| Error::Api {
                    status: 0,
                    body: "could not extract miniProfile.publicIdentifier from /me response"
                        .to_string(),
                    correlation_id: None,
                })
            })
            .await
            .map(|s| s.as_str())
    }

    /// Record the authenticated user's own vanity slug without a network
    /// call, e.g. from a persisted session file.
    ///
    /// Returns `true` when the value was stored, `false` when a value was
    /// already cached (first writer wins, as with any [`tokio::sync::OnceCell`]).
    pub fn set_self_public_id(&self, public_id: &str) -> bool {
        self.self_public_id.set(public_id.to_string()).is_ok()
    }

    /// The authenticated user's own vanity slug when it is already known
    /// offline. `None` means "not known", never "not this one".
    pub fn known_self_public_id(&self) -> Option<&str> {
        self.self_public_id.get().map(String::as_str)
    }

    /// Three-valued, offline-only self-slug test.
    ///
    /// `Some(true)` / `Some(false)` when the user's own slug is known,
    /// `None` when it isn't. The distinction matters: the classifier must
    /// not read "unknown" as "not a self-slug".
    fn slug_is_self(&self, slug: Slug<'_>) -> Option<bool> {
        self.known_self_public_id()
            .map(|me| me.eq_ignore_ascii_case(slug.as_str()))
    }

    /// Opportunistically cache the self slug off a `/me` response.
    fn cache_self_public_id(&self, me: &Value) {
        if let Some(public_id) = extract_self_public_id(me) {
            let _ = self.self_public_id.set(public_id);
        }
    }

    /// Fetch "who viewed my profile" data.
    pub async fn get_profile_viewers(&self) -> Result<Value, Error> {
        self.get("identity/wvmpCards").await
    }

    /// Resolve a public identifier (vanity URL slug) to an `fsd_profile` URN.
    /// Tries the REST miniprofile endpoint, the REST profile endpoint, the
    /// GraphQL profile endpoint, and finally the preload-page scraper.
    ///
    /// On failure returns [`Error::ProfileResolution`], which classifies the
    /// failure (rate limited / not found / self-slug / inconclusive) and
    /// carries the per-endpoint outcomes that produced the classification.
    /// The old behaviour collapsed all of those into one opaque
    /// "could not extract entityUrn from any profile endpoint" string, which
    /// is unusable to a caller because the recoveries are opposites.
    ///
    /// An [`Error::Auth`] from any endpoint short-circuits the whole
    /// resolver: an expired session is not a fact about the requested slug,
    /// and reporting it as "profile not found" sends the caller after the
    /// wrong fix.
    ///
    /// A slug already known to be the caller's own never reaches the
    /// endpoint round: those endpoints answer for other members only, so
    /// trying them is a by-construction failure. The resolver answers from
    /// the `/me` profile URN instead. When the self slug is unknown up
    /// front, the endpoints are tried first and a single `/me` fetch on the
    /// failure path settles the verdict — and still resolves the URN when
    /// the slug turns out to be the caller's own.
    pub async fn resolve_profile_urn(&self, public_id: &str) -> Result<ProfileUrn, Error> {
        let slug = Slug(public_id);
        // A failed `/me` here falls through to the endpoint round so the
        // eventual error still carries per-endpoint outcomes; the
        // classifier below applies the self-slug verdict to it.
        let known_self = self.slug_is_self(slug) == Some(true);
        if let Some(urn) = self.resolve_as_self_if(known_self).await {
            return Ok(urn);
        }

        let mut attempts: Vec<ResolutionAttempt> = Vec::with_capacity(4);
        if let Some(urn) = self.resolve_via_endpoints(slug, &mut attempts).await? {
            return Ok(urn);
        }

        let slug_is_self = self.settle_self_verdict(slug).await;
        if let Some(urn) = self.resolve_as_self_if(slug_is_self == Some(true)).await {
            return Ok(urn);
        }
        let reason = classify_resolution_failure(&attempts, slug_is_self);
        Err(Error::ProfileResolution {
            public_id: public_id.to_string(),
            reason,
            attempts,
        })
    }

    /// Resolve the caller's own URN via `/me`, but only when `is_self`
    /// says the slug is the caller's. `None` on a failed `/me` or a
    /// non-self slug; the caller decides what a miss means.
    async fn resolve_as_self_if(&self, is_self: bool) -> Option<ProfileUrn> {
        if !is_self {
            return None;
        }
        self.my_profile_urn()
            .await
            .ok()
            .map(|urn| ProfileUrn::new(urn.to_string()))
    }

    /// Try each resolution endpoint in order, recording every failure in
    /// `attempts`. `Ok(Some)` on the first hit, `Ok(None)` when all four
    /// missed; an auth error short-circuits via `record_attempt`.
    async fn resolve_via_endpoints(
        &self,
        slug: Slug<'_>,
        attempts: &mut Vec<ResolutionAttempt>,
    ) -> Result<Option<ProfileUrn>, Error> {
        match self.resolve_via_miniprofile(slug).await {
            Ok(urn) => return Ok(Some(ProfileUrn::new(urn))),
            Err(err) => record_attempt(attempts, ENDPOINT_MINIPROFILE, err)?,
        }
        match self.resolve_via_rest_profile(slug).await {
            Ok(urn) => return Ok(Some(ProfileUrn::new(urn))),
            Err(err) => record_attempt(attempts, ENDPOINT_REST_PROFILE, err)?,
        }
        match self.resolve_via_graphql(slug).await {
            Ok(urn) => return Ok(Some(ProfileUrn::new(urn))),
            Err(err) => record_attempt(attempts, ENDPOINT_GRAPHQL, err)?,
        }
        match self.resolve_profile_urn_via_preload(slug.as_str()).await {
            Ok(urn) => return Ok(Some(urn)),
            Err(err) => record_attempt(attempts, ENDPOINT_PRELOAD, err)?,
        }
        Ok(None)
    }

    /// Settle the self-slug verdict after every endpoint has failed.
    ///
    /// Answers offline when the slug is already cached. Otherwise it costs
    /// one `/me` fetch, which is the right trade on this path: a match turns
    /// the failure into a successful resolve, and a mismatch upgrades an
    /// "inconclusive" verdict to an honest one. A failed `/me` leaves the
    /// verdict unknown (`None`), never a false `Some(false)`.
    async fn settle_self_verdict(&self, slug: Slug<'_>) -> Option<bool> {
        if let Some(known) = self.slug_is_self(slug) {
            return Some(known);
        }
        // `my_profile_urn` caches the self slug off the same `/me` response,
        // so one request answers both the verdict and (on a match) the URN.
        match self.my_profile_urn().await {
            Ok(_) => self.slug_is_self(slug),
            Err(_) => None,
        }
    }

    async fn resolve_via_miniprofile(&self, slug: Slug<'_>) -> Result<String, Error> {
        let path = format!("identity/miniprofiles?q=memberIdentity&memberIdentity={slug}");
        let resp = self.get(&path).await?;
        resp.get("elements")
            .and_then(|e| e.as_array())
            .and_then(|arr| arr.first())
            .and_then(|mp| mp.get("dashEntityUrn").or(mp.get("entityUrn")))
            .and_then(|v| v.as_str())
            .map(coerce_to_fsd_profile)
            .ok_or_else(|| no_urn_in_payload(ENDPOINT_MINIPROFILE, slug))
    }

    async fn resolve_via_rest_profile(&self, slug: Slug<'_>) -> Result<String, Error> {
        let path = format!("identity/profiles/{slug}");
        let resp = self.get(&path).await?;
        if let Some(urn) = resp
            .get("miniProfile")
            .and_then(|mp| mp.get("dashEntityUrn"))
            .and_then(|v| v.as_str())
        {
            return Ok(urn.to_string());
        }
        resp.get("entityUrn")
            .and_then(|v| v.as_str())
            .map(coerce_to_fsd_profile)
            .ok_or_else(|| no_urn_in_payload(ENDPOINT_REST_PROFILE, slug))
    }

    /// Resolve a slug via the GraphQL profile query, returning the
    /// `entityUrn` of the first matching profile.
    async fn resolve_via_graphql(&self, slug: Slug<'_>) -> Result<String, Error> {
        let profile = self.get_profile(slug.as_str()).await?;
        profile
            .get("entityUrn")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| no_urn_in_payload(ENDPOINT_GRAPHQL, slug))
    }

    /// Resolve a slug → fsd_profile URN by scraping the
    /// `/preload/custom-invite/?vanityName=<slug>` page. Used as a fallback
    /// after REST/GraphQL paths exhaust their retries.
    pub async fn resolve_profile_urn_via_preload(
        &self,
        public_id: &str,
    ) -> Result<ProfileUrn, Error> {
        let encoded_slug =
            url::form_urlencoded::byte_serialize(public_id.as_bytes()).collect::<String>();
        let url = format!(
            "{}/preload/custom-invite/?vanityName={}",
            BASE_URL, encoded_slug
        );

        let resp = self
            .http()
            .get(&url)
            .header("Csrf-Token", self.jsessionid())
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Error::Api {
                status: resp.status().as_u16(),
                body: format!(
                    "preload page returned non-success for vanityName={}",
                    public_id
                ),
                correlation_id: None,
            });
        }

        let html = resp.text().await?;
        // `status: 0` (not 200) because this is a synthesised error, not an
        // HTTP one: the request succeeded and the page simply carried no
        // URN. The crate-wide convention is that 0 means "we made this up",
        // and `EndpointOutcome::from_error` reads it as an empty answer.
        extract_profile_urn_from_preload_html(&html, Slug(public_id))
            .map(ProfileUrn::new)
            .ok_or_else(|| no_urn_in_payload(ENDPOINT_PRELOAD, Slug(public_id)))
    }
}

/// The contributors of a project. For the signed-in member's own profile
/// their errors come back on every try, so no retry gives a clean answer.
const CONTRIBUTORS: &str = "contributorsResolutionResults";

/// The ring around the profile photo. It fails now and then, on any profile.
const PHOTO_RING: &str = "profileRingStatusCollection";

/// True when waiting for a better profile answer is pointless: contributors
/// failed, and nothing else did except perhaps the photo ring. Nothing in
/// `li` reads these two. A failed ring alone is worth a retry, because it
/// usually comes with the next answer. Measured in `re/profile_fields.md`.
fn only_unread_parts_failed(answer: &Value) -> bool {
    let Some(errors) = answer["errors"].as_array() else {
        return false;
    };
    let failed_parts: Vec<Option<&str>> = errors
        .iter()
        .map(|error| failed_unread_part(answer, error))
        .collect();
    failed_parts.contains(&Some(CONTRIBUTORS)) && !failed_parts.contains(&None)
}

/// The unread part that an error lies in. `None` when it lies elsewhere, or
/// when the object that part belongs to did not arrive.
fn failed_unread_part(answer: &Value, error: &Value) -> Option<&'static str> {
    let path = error["path"].as_array()?;
    let (depth, part) = path.iter().enumerate().find_map(|(depth, step)| {
        let part = [CONTRIBUTORS, PHOTO_RING].into_iter().find(|p| step == p)?;
        Some((depth, part))
    })?;
    follow_graphql_path(answer, &path[..depth])?
        .is_object()
        .then_some(part)
}

/// Follow the `path` of a GraphQL error, field names and list positions,
/// into the answer's `data`.
fn follow_graphql_path<'a>(answer: &'a Value, path: &[Value]) -> Option<&'a Value> {
    path.iter()
        .try_fold(&answer["data"], |node, step| match step.as_u64() {
            Some(position) => node.get(usize::try_from(position).ok()?),
            None => node.get(step.as_str()?),
        })
}

/// Take the first profile out of a raw `ProfilesByMemberIdentity` answer.
///
/// For the signed-in member LinkedIn sends the whole profile beside errors
/// from its `profileProjects` part, so errors alone don't fail the lookup.
/// Beside errors, though, only an element with an `entityUrn` counts as a
/// profile. Otherwise the GraphQL errors are returned: a "no element" error
/// (status 0) would read as an empty answer in [`EndpointOutcome`], and the
/// resolver could then report a failed lookup as "not found".
fn first_profile(mut raw: Value) -> Result<Value, Error> {
    let graphql_errors = check_graphql_errors(&raw);
    let first = raw
        .pointer_mut("/data/identityDashProfilesByMemberIdentity/elements/0")
        .filter(|first| graphql_errors.is_ok() || first["entityUrn"].is_string());
    if let Some(first) = first {
        return Ok(first.take());
    }
    graphql_errors?;
    // Error path only: report a missing envelope key with the usual
    // unwrap_graphql message before falling back to the elements[0] one.
    unwrap_graphql(raw.clone(), "identityDashProfilesByMemberIdentity")?;
    Err(Error::Api {
        status: 0,
        body: format!(
            "unexpected GraphQL response shape (missing elements[0] in identityDashProfilesByMemberIdentity): {}",
            serde_json::to_string(&raw).unwrap_or_default()
        ),
        correlation_id: None,
    })
}

/// Record one failed resolver step, or bail out of the whole resolver.
///
/// Returns `Err` only for errors that are facts about the *session* rather
/// than about the requested slug (currently [`Error::Auth`]); the caller
/// propagates those untouched with `?`.
fn record_attempt(
    attempts: &mut Vec<ResolutionAttempt>,
    endpoint: &'static str,
    err: Error,
) -> Result<(), Error> {
    if matches!(err, Error::Auth(_)) {
        return Err(err);
    }
    attempts.push(ResolutionAttempt::from_error(endpoint, &err));
    Ok(())
}

/// Synthesised "the endpoint answered but carried no URN" error.
fn no_urn_in_payload(endpoint: &str, slug: Slug<'_>) -> Error {
    Error::Api {
        status: 0,
        body: format!("{endpoint} returned no profile URN for '{slug}'"),
        correlation_id: None,
    }
}

/// Classify a fully-failed resolution from the per-endpoint outcomes and an
/// offline self-slug verdict.
///
/// `slug_is_self` is three-valued on purpose: `None` means the client does
/// not know the authenticated user's own slug, and must not be read as
/// `Some(false)`.
///
/// Precedence, and why:
///
/// 1. **Self-slug** outranks everything. It is a permanent structural fact
///    about these endpoints, so backing off and retrying would spend quota
///    on a request that can never succeed.
/// 2. **Rate limited** next, keyed on a real HTTP 429 that survived the
///    client's own retry loop or on LinkedIn's 999 bot-challenge status,
///    never on a guess about response shape.
/// 3. **Not found** only when every endpoint gave a clean absence (404 or
///    an empty payload). One odd status is enough to disqualify it.
/// 4. Otherwise **inconclusive**, which is a real answer rather than a
///    dressed-up "not found".
fn classify_resolution_failure(
    attempts: &[ResolutionAttempt],
    slug_is_self: Option<bool>,
) -> ProfileResolutionFailure {
    if slug_is_self == Some(true) {
        return ProfileResolutionFailure::SelfSlugUnsupported;
    }
    if attempts.iter().any(|a| {
        matches!(
            a.outcome,
            EndpointOutcome::Status(429) | EndpointOutcome::Status(999)
        )
    }) {
        return ProfileResolutionFailure::RateLimited;
    }
    let every_endpoint_says_absent = !attempts.is_empty()
        && attempts.iter().all(|a| {
            matches!(
                a.outcome,
                EndpointOutcome::Empty | EndpointOutcome::Status(404)
            )
        });
    if every_endpoint_says_absent {
        return ProfileResolutionFailure::NotFound;
    }
    ProfileResolutionFailure::Inconclusive
}

/// Pull `miniProfile.publicIdentifier` out of a `/me` response.
fn extract_self_public_id(me: &Value) -> Option<String> {
    me.get("miniProfile")
        .and_then(|mp| mp.get("publicIdentifier"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Convert `fs_miniProfile` / `fs_profile` URNs to the modern `fsd_profile`
/// form, leaving already-correct URNs alone.
fn coerce_to_fsd_profile(urn: &str) -> String {
    if urn.contains("fs_miniProfile") || urn.contains("fs_profile") {
        urn.replace("fs_miniProfile", "fsd_profile")
            .replace("fs_profile", "fsd_profile")
    } else {
        urn.to_string()
    }
}

/// Extract the fsd_profile URN paired with a given slug from the preload
/// custom-invite page's embedded JSON state.
///
/// The page is a 1MB+ HTML document; the relevant JSON is doubly encoded
/// (an HTML-escaped `&quot;` string inside a `<code>` block) so quote
/// characters appear as `&quot;`. The viewer's URN appears earlier in the
/// document, so we anchor on the slug and look 500 bytes back for the
/// nearest preceding `entityUrn` value.
fn extract_profile_urn_from_preload_html(html: &str, slug: Slug<'_>) -> Option<String> {
    let slug_marker = format!("publicIdentifier&quot;:&quot;{}&quot;", slug);
    let slug_pos = html.find(&slug_marker)?;
    let window_start = slug_pos.saturating_sub(500);
    let window = &html[window_start..slug_pos];

    let urn_key = "entityUrn&quot;:&quot;urn:li:fsd_profile:";
    let urn_key_pos = window.rfind(urn_key)?;
    let urn_start = window_start + urn_key_pos + "entityUrn&quot;:&quot;".len();
    let rel_end = html[urn_start..].find("&quot;")?;
    let urn = &html[urn_start..urn_start + rel_end];

    if urn.starts_with("urn:li:fsd_profile:") {
        Some(urn.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
