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
errors. The client treats this error text as temporary and asks 3 more times
first, so a profile that always comes with it takes about 7 seconds longer.
