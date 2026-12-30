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
        let path = "voyagerRelationshipsDashMemberRelationships\
                    ?action=verifyQuotaAndCreateV2\
                    &decorationId=com.linkedin.voyager.dash.deco.relationships.InvitationCreationResultWithInvitee-2";
        self.post(path, &invite_body(profile_urn, message)).await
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
        self.post_action(
            &invitation_action_path(invitation_urn, "accept"),
            &accept_body(shared_secret),
        )
        .await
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
        self.post_action(
            &invitation_action_path(invitation_urn, "withdraw"),
            &serde_json::json!({ "invitationType": "CONNECTION" }),
        )
        .await
    }
}

/// Address of an action on one invitation: `accept` or `withdraw`.
fn invitation_action_path(invitation_urn: &InvitationUrn, action: &str) -> String {
    format!(
        "voyagerRelationshipsDashInvitations/{}?action={}",
        restli_encode_string(invitation_urn.as_str()),
        action
    )
}

/// Body of an accept. The `invitationType` was required for a withdraw at
/// the same address; an accept has not been checked live yet. See
/// `re/invitations.md`.
fn accept_body(shared_secret: &str) -> Value {
    serde_json::json!({
        "invitationType": "CONNECTION",
        "sharedSecret": shared_secret
    })
}

/// Body of a connection request. The note goes in `customMessage`; an
/// invitation with a note has not been checked live yet. See
/// `re/connection_request.md`.
fn invite_body(profile_urn: &ProfileUrn, note: Option<&str>) -> Value {
    let mut body = serde_json::json!({
        "invitee": {
            "inviteeUnion": {
                "memberProfile": profile_urn.as_str()
            }
        }
    });
    if let Some(note) = note {
        body["customMessage"] = Value::from(note);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn invitation_actions_address_the_encoded_urn() {
        let urn = InvitationUrn::from("urn:li:fsd_invitation:7000000000000000001".to_string());
        for action in ["accept", "withdraw"] {
            assert_eq!(
                invitation_action_path(&urn, action),
                format!(
                    "voyagerRelationshipsDashInvitations/\
                     urn%3Ali%3Afsd_invitation%3A7000000000000000001?action={action}"
                )
            );
        }
    }

    #[test]
    fn accept_sends_the_invitation_type_with_the_secret() {
        assert_eq!(
            accept_body("abc123"),
            json!({"invitationType": "CONNECTION", "sharedSecret": "abc123"})
        );
    }

    #[test]
    fn invite_sends_a_note_only_when_there_is_one() {
        let urn = ProfileUrn::from("urn:li:fsd_profile:ACoAAA111".to_string());
        let invitee = json!({"inviteeUnion": {"memberProfile": "urn:li:fsd_profile:ACoAAA111"}});
        assert_eq!(invite_body(&urn, None), json!({"invitee": invitee}));
        assert_eq!(
            invite_body(&urn, Some("Hi Jane")),
            json!({"invitee": invitee, "customMessage": "Hi Jane"})
        );
    }
}
