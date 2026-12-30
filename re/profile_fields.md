# Profile Fields: What LinkedIn Fills

Which fields of a `profile view` answer carry location, followers and
industry. Checked 30-12-2026 on one live answer for another member's profile
(`get_profile`, query ID `5f50f83f76a1e270603613bdd0fb0252`, variable
`memberIdentity`). One profile only, so a field that was empty here may be
filled for someone else. The values below are made up.

| What | Filled | Null or missing |
|------|--------|-----------------|
| Location | `geoLocation.geo.defaultLocalizedName` ("City, Region, Country"), `geoLocation.geo.defaultLocalizedNameWithoutCountryName` ("City, Region") | `locationName` is there but null |
| Followers | `followingState.followerCount`, and the same number in `profileProfileActions.overflowActionsResolutionResults[].followingState.followerCount` | `networkInfo` and `followersCount` are missing |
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
  "followingState": { "followeeCount": null, "followerCount": 1234 }
}
```

`profile view` and `profile view --summary` read the three values through the
same functions in `linkedin-cli/src/profile.rs`: `profile_location`,
`profile_industry` and `follower_count`. They try the filled field first and
keep the older ones as fallbacks.
