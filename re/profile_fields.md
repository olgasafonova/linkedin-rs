# Profile Fields: What LinkedIn Fills

Which fields of a `profile view` answer carry location, followers,
connections and industry. Checked 30-12-2026 on one live answer for another
member's profile (`get_profile`, query ID `5f50f83f76a1e270603613bdd0fb0252`,
variable `memberIdentity`). One profile only, so a field that was empty here
may be filled for someone else. The connections field was also checked on the
signed-in member's own profile, where it held the same number as the web page.
The values below are made up.

| What | Filled | Null or missing |
|------|--------|-----------------|
| Location | `geoLocation.geo.defaultLocalizedName` ("City, Region, Country"), `geoLocation.geo.defaultLocalizedNameWithoutCountryName` ("City, Region") | `locationName` is there but null |
| Followers | `followingState.followerCount`, and the same number in `profileProfileActions.overflowActionsResolutionResults[].followingState.followerCount` | `networkInfo` and `followersCount` are missing |
| Connections | `connections.paging.total`; `connections.elements` is empty | `networkInfo`, `memberRelationship.connectionsCount` and `connectionsCount` are missing |
| Industry | `industry.name`; `industry` is an object with `entityUrn` and `name` | `industryName` and `industryUrn` are missing |

```json
{
  "locationName": null,
  "geoLocation": {
    "geo": {
      "defaultLocalizedName": "Aarhus, Central Denmark Region, Denmark",
      "defaultLocalizedNameWithoutCountryName": "Aarhus, Central Denmark Region",
      "countryISOCode": "DK"
    }
  },
  "industry": { "entityUrn": "urn:li:fsd_industry:4", "name": "Computer Software" },
  "followingState": { "followeeCount": null, "followerCount": 1234 },
  "connections": { "elements": [], "paging": { "count": 1, "start": 0, "total": 42 } }
}
```

`profile view` and `profile view --summary` read location, industry and
followers through the same functions in `linkedin-cli/src/profile.rs`:
`profile_location`, `profile_industry` and `follower_count`. `profile view` and
`profile audit` read the connections through `connection_count`; `--summary`
doesn't show them. All four functions try the filled field first and keep the
older ones as fallbacks.

## Your own profile comes with errors

For the signed-in member LinkedIn sent the whole profile in `data` (headline,
positions, education, connections) and 3 entries in `errors` beside it,
"Internal error fetching data from downstream." (30-12-2026). Their path lies
inside one sub-part, the contributors of a project:

```json
{
  "data": { "identityDashProfilesByMemberIdentity": { "elements": [{ "headline": "Engineer" }] } },
  "errors": [
    {
      "message": "Internal error fetching data from downstream.",
      "path": ["identityDashProfilesByMemberIdentity", "elements", 0,
               "profileProjects", "elements", 0, "contributorsResolutionResults"]
    }
  ]
}
```

So `get_profile` and `visit_profile` use `graphql_get_partial` and return the
profile when it has an `entityUrn`. Without one, the caller gets the GraphQL
errors.

### Which errors are worth a retry

The same error text also stands for passing problems. Six answers for the own
profile and six for another member's, one request each, on 30-12-2026:

| Part that failed | Own profile | Other profile |
|---|---|---|
| `profileProjects`, contributors | 6 of 6 | 0 of 6 |
| `profileRingStatusCollection` (ring around the photo) | 2 of 6 | 2 of 6 |
| `memberRelationship` | 2 of 6 | 0 of 6 |
| `profilePositionGroups` | 1 of 6 | 0 of 6 |
| `profileVideoPreview` | 0 of 6 | 1 of 6 |

So the client normally asks up to 3 more times, with pauses of 1, 2 and 4
seconds. It stops as soon as contributors failed and nothing else did except
perhaps the ring (`only_unread_parts_failed` in
`linkedin-api/src/client/profile.rs`): the contributors fail every time, and
nothing in `li` reads these two parts. In `--json` output of such a profile the
ring can therefore be null. A failed ring on its own is still retried.
