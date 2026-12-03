//! Analytics API methods on `LinkedInClient`.
//!
//! Covers: profile appearances (all appearances, search appearances, and
//! where the profile appeared).

use serde_json::Value;

use crate::error::Error;

use super::internal::{graphql_params, unwrap_graphql};
use super::LinkedInClient;

impl LinkedInClient {
    /// Fetch the signed-in member's "Profile appearances" analytics: all
    /// appearances, search appearances, the change over the period, and
    /// where the profile appeared (posts, comments, search, ...).
    ///
    /// Returns the `premiumDashAnalyticsViewByAnalyticsEntity` collection
    /// as LinkedIn sends it: one view whose cards carry the numbers as
    /// display text. `urn:li:dummy:-1` stands for the signed-in member.
    ///
    /// The response routinely lists errors for upsell slots inside the
    /// cards beside a full `data` payload, so this uses
    /// [`graphql_get_partial`](Self::graphql_get_partial). Query hash and
    /// variables copied from the web analytics page and checked live on
    /// 03-12-2026.
    pub async fn get_search_appearances(&self) -> Result<Value, Error> {
        let params = graphql_params(
            "(analyticsEntityUrn:(activityUrn:urn%3Ali%3Adummy%3A-1),query:(),surfaceType:SEARCH_APPEARANCES)",
            "voyagerPremiumDashAnalyticsView.7338fd167f39d708a03e3c4223409636",
            "PremiumDashAnalyticsView",
        );
        let raw = self.graphql_get_partial(&params).await?;
        unwrap_graphql(raw, "premiumDashAnalyticsViewByAnalyticsEntity")
    }
}
