//! Connection-graph API methods on `LinkedInClient`.

use serde_json::Value;

use crate::error::Error;
use crate::urn::{InvitationUrn, ProfileUrn};

use super::internal::{graphql_params, restli_encode_string, unwrap_graphql};
use super::LinkedInClient;

impl LinkedInClient {
    /// Fetch the user's connections (sorted RECENTLY_ADDED).
    pub async fn get_connections(&self, start: u32, count: u32) -> Result<Value, Error> {
        let path = format!(
            "relationships/connections?start={}&count={}&sortType=RECENTLY_ADDED",
            start, count
        );
        self.get(&path).await
    }

    /// Send a connection request (invitation) via the Dash
    /// MemberRelationships `verifyQuotaAndCreateV2` action.
    pub async fn send_connection_request(
        &self,
        profile_urn: &ProfileUrn,
        message: Option<&str>,
    ) -> Result<Value, Error> {
        let mut payload = serde_json::json!({
            "invitee": {
                "inviteeUnion": {
                    "memberProfile": profile_urn.as_str()
                }
            }
        });
        if let Some(msg) = message {
            payload
                .as_object_mut()
                .unwrap()
                .insert("message".to_string(), Value::String(msg.to_string()));
        }
        let path = "voyagerRelationshipsDashMemberRelationships\
                    ?action=verifyQuotaAndCreateV2\
                    &decorationId=com.linkedin.voyager.dash.deco.relationships.InvitationCreationResultWithInvitee-2";
        self.post(path, &payload).await
    }

    /// Fetch pending (received) connection invitations.
    pub async fn get_invitations(&self, start: u32, count: u32) -> Result<Value, Error> {
        let variables = format!("(start:{},count:{},includeInsights:true)", start, count);
        let params = graphql_params(
            &variables,
            "voyagerRelationshipsDashInvitationViews.48949225027e0a85d063176777f08e7f",
            "ReceivedInvitationViews",
        );
        let raw = self.graphql_get(&params).await?;
        unwrap_graphql(raw, "relationshipsDashInvitationViewsByReceived")
    }

    /// Accept a pending connection invitation.
    pub async fn accept_invitation(
        &self,
        invitation_urn: &InvitationUrn,
        shared_secret: &str,
    ) -> Result<Value, Error> {
        let path = format!(
            "voyagerRelationshipsDashInvitations/{}?action=accept",
            invitation_urn
        );
        let body = serde_json::json!({
            "invitationUrn": invitation_urn.as_str(),
            "sharedSecret": shared_secret
        });
        self.post_action(&path, &body).await
    }

    /// Fetch pending connection invitations the member has sent, newest
    /// first. LinkedIn reports no total here; see `re/invitations.md`.
    pub async fn get_sent_invitations(&self, start: u32, count: u32) -> Result<Value, Error> {
        let path = format!(
            "voyagerRelationshipsDashSentInvitationViews\
             ?q=invitationType&invitationType=CONNECTION&start={}&count={}",
            start, count
        );
        self.get(&path).await
    }

    /// Withdraw a sent (pending) connection invitation. Takes no shared
    /// secret: LinkedIn shows the sender only the placeholder "dummy".
    pub async fn withdraw_invitation(
        &self,
        invitation_urn: &InvitationUrn,
    ) -> Result<Value, Error> {
        let path = format!(
            "voyagerRelationshipsDashInvitations/{}?action=withdraw",
            restli_encode_string(invitation_urn.as_str())
        );
        let body = serde_json::json!({ "invitationType": "CONNECTION" });
        self.post_action(&path, &body).await
    }
}
