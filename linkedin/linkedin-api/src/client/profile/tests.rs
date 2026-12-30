use super::*;

#[test]
fn preload_extractor_finds_target_urn() {
    let html = r#"
        <code>
        {&quot;data&quot;:{&quot;identityProfile&quot;:[{
        &quot;firstName&quot;:&quot;Test&quot;,
        &quot;lastName&quot;:&quot;Viewer&quot;,
        &quot;dashEntityUrn&quot;:&quot;urn:li:fsd_profile:ACoAAA111VIEWER&quot;,
        &quot;publicIdentifier&quot;:&quot;test-viewer&quot;
        }]}}
        ...lots of unrelated bytes...
        {&quot;target&quot;:{
        &quot;entityUrn&quot;:&quot;urn:li:fsd_profile:ACoAAA222TARGET&quot;,
        &quot;emailRequired&quot;:false,
        &quot;publicIdentifier&quot;:&quot;target-user&quot;
        }}
        </code>"#;

    let urn = extract_profile_urn_from_preload_html(html, Slug("target-user")).unwrap();
    assert_eq!(urn, "urn:li:fsd_profile:ACoAAA222TARGET");
}

#[test]
fn preload_extractor_picks_correct_urn_when_viewer_listed_first() {
    let html = r#"&quot;entityUrn&quot;:&quot;urn:li:fsd_profile:VIEWER&quot;,&quot;publicIdentifier&quot;:&quot;me&quot;,...later...&quot;entityUrn&quot;:&quot;urn:li:fsd_profile:TARGET&quot;,&quot;publicIdentifier&quot;:&quot;target-slug&quot;"#;
    let urn = extract_profile_urn_from_preload_html(html, Slug("target-slug")).unwrap();
    assert_eq!(urn, "urn:li:fsd_profile:TARGET");
}

#[test]
fn preload_extractor_returns_none_when_slug_absent() {
    let html = r#"&quot;publicIdentifier&quot;:&quot;someone-else&quot;"#;
    assert!(extract_profile_urn_from_preload_html(html, Slug("missing")).is_none());
}

// ----- raw answer to profile -----

/// A profile answer with these `elements`, plus the error LinkedIn sent
/// for the signed-in member's own profile on 30-12-2026.
fn answer_with_errors(elements: Value) -> Value {
    serde_json::json!({
        "data": { "identityDashProfilesByMemberIdentity": { "elements": elements } },
        "errors": [{
            "message": "Internal error fetching data from downstream.",
            "path": [
                "identityDashProfilesByMemberIdentity", "elements", 0,
                "profileProjects", "elements", 0, "contributorsResolutionResults"
            ]
        }]
    })
}

/// A profile with one project, and an error for each of these paths below it.
fn profile_with_errors_at(paths: &[Value]) -> Value {
    let errors: Vec<Value> = paths
        .iter()
        .map(|below| {
            let mut path = vec![
                Value::from("identityDashProfilesByMemberIdentity"),
                Value::from("elements"),
                Value::from(0),
            ];
            path.extend(below.as_array().into_iter().flatten().cloned());
            serde_json::json!({
                "message": "Internal error fetching data from downstream.",
                "path": path
            })
        })
        .collect();
    serde_json::json!({
        "data": { "identityDashProfilesByMemberIdentity": { "elements": [{
            "entityUrn": "urn:li:fsd_profile:ACoAAA111",
            "profileProjects": { "elements": [{ "contributorsResolutionResults": [null] }] },
            "profileRingStatusCollection": null
        }] } },
        "errors": errors
    })
}

fn contributor_path(project: u64) -> Value {
    serde_json::json!([
        "profileProjects",
        "elements",
        project,
        "contributorsResolutionResults",
        0,
        "standardizedContributor",
        "profile"
    ])
}

#[test]
fn own_profile_is_good_enough_when_only_contributors_and_the_ring_failed() {
    let ring = serde_json::json!(["profileRingStatusCollection"]);
    for paths in [
        vec![contributor_path(0)],
        vec![ring.clone(), contributor_path(0), contributor_path(0)],
    ] {
        let answer = profile_with_errors_at(&paths);
        assert!(only_unread_parts_failed(&answer), "{answer}");
    }
}

#[test]
fn profile_is_worth_a_retry_when_something_else_failed() {
    let ring = serde_json::json!(["profileRingStatusCollection"]);
    let positions = serde_json::json!(["profilePositionGroups", "elements", 0]);
    let relationship = serde_json::json!(["memberRelationship"]);
    for paths in [
        // As for another member: the ring usually comes with the next answer.
        vec![ring],
        vec![contributor_path(0), positions],
        vec![contributor_path(0), relationship],
        // The project that the error is about did not arrive.
        vec![contributor_path(7)],
    ] {
        let answer = profile_with_errors_at(&paths);
        assert!(!only_unread_parts_failed(&answer), "{answer}");
    }

    let mut no_path = profile_with_errors_at(&[contributor_path(0)]);
    no_path["errors"][0]["path"] = Value::Null;
    assert!(!only_unread_parts_failed(&no_path));

    let mut no_profile = profile_with_errors_at(&[contributor_path(0)]);
    no_profile["data"]["identityDashProfilesByMemberIdentity"]["elements"][0] = Value::Null;
    assert!(!only_unread_parts_failed(&no_profile));
}

fn api_status_and_body(err: Error) -> (u16, String) {
    match err {
        Error::Api { status, body, .. } => (status, body),
        other => panic!("expected Error::Api, got {other:?}"),
    }
}

#[test]
fn first_profile_accepts_a_profile_beside_errors_from_a_sub_part() {
    let profile = serde_json::json!({
        "entityUrn": "urn:li:fsd_profile:ACoAAA111",
        "headline": "Engineer",
        "connections": { "elements": [], "paging": { "count": 1, "start": 0, "total": 42 } },
        "profileProjects": { "elements": [{ "contributorsResolutionResults": null }] }
    });
    let raw = answer_with_errors(serde_json::json!([profile.clone()]));
    let got = first_profile(raw).expect("profile is in data");
    assert_eq!(got, profile);
}

#[test]
fn first_profile_returns_the_graphql_errors_when_no_profile_came() {
    let no_profile = [
        serde_json::json!([]),
        serde_json::json!([null]),
        serde_json::json!([{ "entityUrn": null, "headline": null }]),
    ];
    for elements in no_profile {
        let err = first_profile(answer_with_errors(elements.clone())).unwrap_err();
        let mut attempts = all_absent();
        attempts[2] = ResolutionAttempt::from_error(ENDPOINT_GRAPHQL, &err);

        assert_eq!(
            api_status_and_body(err),
            (
                200,
                "GraphQL errors: Internal error fetching data from downstream.".to_string()
            ),
            "elements={elements}"
        );
        assert_eq!(
            classify_resolution_failure(&attempts, Some(false)),
            ProfileResolutionFailure::Inconclusive,
            "a failed lookup must not turn into not-found, elements={elements}"
        );
    }
}

#[test]
fn first_profile_without_errors_names_the_missing_part() {
    let cases = [
        (
            serde_json::json!({
                "data": { "identityDashProfilesByMemberIdentity": { "elements": [] } }
            }),
            "(missing elements[0] in identityDashProfilesByMemberIdentity)",
        ),
        (
            serde_json::json!({ "data": {} }),
            "(missing data.identityDashProfilesByMemberIdentity)",
        ),
    ];
    for (raw, expected) in cases {
        let (status, body) = api_status_and_body(first_profile(raw).unwrap_err());
        assert_eq!(status, 0);
        assert!(body.contains(expected), "{body}");
    }
}

// ----- resolution failure classification -----

fn attempt(endpoint: &'static str, outcome: EndpointOutcome) -> ResolutionAttempt {
    ResolutionAttempt { endpoint, outcome }
}

/// The shape of a slug nobody has ever heard of: clean absence everywhere.
fn all_absent() -> Vec<ResolutionAttempt> {
    vec![
        attempt(ENDPOINT_MINIPROFILE, EndpointOutcome::Empty),
        attempt(ENDPOINT_REST_PROFILE, EndpointOutcome::Status(404)),
        attempt(ENDPOINT_GRAPHQL, EndpointOutcome::Empty),
        attempt(ENDPOINT_PRELOAD, EndpointOutcome::Empty),
    ]
}

#[test]
fn classify_all_absent_is_not_found() {
    assert_eq!(
        classify_resolution_failure(&all_absent(), Some(false)),
        ProfileResolutionFailure::NotFound
    );
}

#[test]
fn classify_unknown_self_identity_still_reports_not_found() {
    // `None` (self slug unknown) must not block the not-found verdict.
    assert_eq!(
        classify_resolution_failure(&all_absent(), None),
        ProfileResolutionFailure::NotFound
    );
}

#[test]
fn classify_any_429_is_rate_limited() {
    let mut attempts = all_absent();
    attempts[1].outcome = EndpointOutcome::Status(429);
    assert_eq!(
        classify_resolution_failure(&attempts, Some(false)),
        ProfileResolutionFailure::RateLimited
    );
}

#[test]
fn classify_999_challenge_is_rate_limited() {
    // 999 is LinkedIn's bot-challenge status: back off and retry later,
    // exactly the RateLimited recovery, and nothing about the slug.
    let mut attempts = all_absent();
    attempts[2].outcome = EndpointOutcome::Status(999);
    assert_eq!(
        classify_resolution_failure(&attempts, Some(false)),
        ProfileResolutionFailure::RateLimited
    );
}

#[test]
fn classify_self_slug_outranks_rate_limit() {
    // Both signals present. Waiting out the 429 would never help, so the
    // self-slug verdict has to win.
    let mut attempts = all_absent();
    attempts[0].outcome = EndpointOutcome::Status(429);
    assert_eq!(
        classify_resolution_failure(&attempts, Some(true)),
        ProfileResolutionFailure::SelfSlugUnsupported
    );
}

#[test]
fn classify_self_slug_on_clean_absence() {
    assert_eq!(
        classify_resolution_failure(&all_absent(), Some(true)),
        ProfileResolutionFailure::SelfSlugUnsupported
    );
}

#[test]
fn classify_odd_status_is_inconclusive_not_not_found() {
    // A 403 (block/captcha) or a 5xx is not evidence the profile is
    // missing, so it must not be laundered into NotFound.
    for status in [403u16, 500] {
        let mut attempts = all_absent();
        attempts[3].outcome = EndpointOutcome::Status(status);
        assert_eq!(
            classify_resolution_failure(&attempts, Some(false)),
            ProfileResolutionFailure::Inconclusive,
            "status {status} must stay inconclusive"
        );
    }
}

#[test]
fn classify_transport_failure_is_inconclusive() {
    let mut attempts = all_absent();
    attempts[0].outcome = EndpointOutcome::Transport("connection reset".to_string());
    assert_eq!(
        classify_resolution_failure(&attempts, Some(false)),
        ProfileResolutionFailure::Inconclusive
    );
}

#[test]
fn classify_no_attempts_is_inconclusive() {
    assert_eq!(
        classify_resolution_failure(&[], None),
        ProfileResolutionFailure::Inconclusive
    );
}

#[test]
fn synthesised_empty_error_maps_to_empty_outcome() {
    let err = no_urn_in_payload(ENDPOINT_GRAPHQL, Slug("someone"));
    assert_eq!(EndpointOutcome::from_error(&err), EndpointOutcome::Empty);
}

#[test]
fn http_status_error_maps_to_status_outcome() {
    let err = Error::Api {
        status: 429,
        body: "too many requests".to_string(),
        correlation_id: None,
    };
    assert_eq!(
        EndpointOutcome::from_error(&err),
        EndpointOutcome::Status(429)
    );
}

#[test]
fn record_attempt_bails_out_on_auth_error() {
    let mut attempts = Vec::new();
    let result = record_attempt(
        &mut attempts,
        ENDPOINT_MINIPROFILE,
        Error::Auth("session expired".to_string()),
    );
    assert!(result.is_err(), "auth errors must short-circuit");
    assert!(
        attempts.is_empty(),
        "an auth failure is not an endpoint verdict about the slug"
    );
}

#[test]
fn record_attempt_collects_non_auth_error() {
    let mut attempts = Vec::new();
    record_attempt(
        &mut attempts,
        ENDPOINT_REST_PROFILE,
        Error::Api {
            status: 404,
            body: String::new(),
            correlation_id: None,
        },
    )
    .expect("non-auth errors must be collected, not propagated");
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].endpoint, ENDPOINT_REST_PROFILE);
    assert_eq!(attempts[0].outcome, EndpointOutcome::Status(404));
}

// ----- self-slug identity -----

#[test]
fn extract_self_public_id_reads_mini_profile() {
    let me = serde_json::json!({
        "miniProfile": { "publicIdentifier": "jane-doe-42" }
    });
    assert_eq!(extract_self_public_id(&me), Some("jane-doe-42".to_string()));
}

#[test]
fn extract_self_public_id_rejects_missing_and_empty() {
    assert!(extract_self_public_id(&serde_json::json!({})).is_none());
    assert!(extract_self_public_id(
        &serde_json::json!({ "miniProfile": { "publicIdentifier": "" } })
    )
    .is_none());
}

#[test]
fn slug_is_self_is_unknown_until_seeded() {
    let client = LinkedInClient::new().expect("client creation must succeed");
    assert_eq!(client.slug_is_self(Slug("olgasafonova")), None);
    assert!(client.known_self_public_id().is_none());
}

#[test]
fn slug_is_self_matches_case_insensitively_once_seeded() {
    let client = LinkedInClient::new().expect("client creation must succeed");
    assert!(client.set_self_public_id("olgasafonova"));
    assert_eq!(client.slug_is_self(Slug("OlgaSafonova")), Some(true));
    assert_eq!(client.slug_is_self(Slug("eric-vyacheslav")), Some(false));
}

#[test]
fn set_self_public_id_is_first_writer_wins() {
    let client = LinkedInClient::new().expect("client creation must succeed");
    assert!(client.set_self_public_id("first"));
    assert!(!client.set_self_public_id("second"));
    assert_eq!(client.known_self_public_id(), Some("first"));
}

#[test]
fn preload_extractor_returns_none_when_no_urn_in_window() {
    let big_padding = "x".repeat(2000);
    let html = format!(
            "&quot;entityUrn&quot;:&quot;urn:li:fsd_profile:TARGET&quot; {} &quot;publicIdentifier&quot;:&quot;jomar&quot;",
            big_padding
        );
    assert!(extract_profile_urn_from_preload_html(&html, Slug("jomar")).is_none());
}
