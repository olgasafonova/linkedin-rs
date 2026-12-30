# Invitations (Connection Requests)

## Overview

LinkedIn's invitation system handles connection requests between members.
The international Android app uses the Dash/GraphQL surface for listing
invitations and the Dash REST endpoint for accepting/ignoring them.

## Listing Pending Invitations

### Endpoint

**Dash GraphQL finder**: `voyagerRelationshipsDashInvitationViews`

```
GET /voyager/api/graphql?variables=(start:{N},count:{N},includeInsights:true)&queryId=voyagerRelationshipsDashInvitationViews.48949225027e0a85d063176777f08e7f&queryName=ReceivedInvitationViews
```

### Source

Discovered in `MynetworkGraphQLClient.receivedInvitationViews()` in the
decompiled international APK (`com.linkedin.android.mynetwork.graphql`).

```java
Query m = FieldSet$$ExternalSyntheticOutline0.m(
    "voyagerRelationshipsDashInvitationViews.48949225027e0a85d063176777f08e7f",
    "ReceivedInvitationViews"
);
m.operationType = "FINDER";
m.setVariable(num, "count");
m.setVariable(Boolean.TRUE, "includeInsights");
m.setVariable(list, "invitationTypes");      // optional filter
m.setVariable(str, "paginationToken");       // optional cursor
m.setVariable(num2, "start");
```

### Variables

| Variable | Type | Required | Description |
|----------|------|----------|-------------|
| `start` | Integer | Yes | Pagination offset (0-based) |
| `count` | Integer | Yes | Page size |
| `includeInsights` | Boolean | Yes | Always `true` to get connection insights |
| `invitationTypes` | List | No | Filter by invitation type (CONNECTION, etc.) |
| `paginationToken` | String | No | Cursor-based pagination token |

### Response Shape

```
data.relationshipsDashInvitationViewsByReceived: {
  elements: [InvitationView],
  paging: { start, count, total }
}
```

Each `InvitationView` contains:
- `title.text` -- inviter's display name
- `subtitle.text` -- inviter's headline/occupation
- `sentTimeLabel` -- human-readable time string (e.g. "2 days ago")
- `typeLabel` -- invitation type label
- `invitation` -- nested `Invitation` object with:
  - `entityUrn` -- invitation URN (`urn:li:fsd_invitation:{id}`)
  - `sharedSecret` -- CSRF token for accept/ignore actions
  - `genericInvitationType` -- enum: `CONNECTION`, `EVENT`, `ORGANIZATION`, etc.
  - `inviter` -- profile of the person who sent the invitation
  - `message` -- optional custom message from inviter
  - `sentTime` -- epoch milliseconds timestamp
  - `invitationId` -- numeric invitation ID
  - `trackingId` -- base64-encoded tracking ID

### Models

From decompiled `InvitationView.java` and `Invitation.java`:
- Package: `com.linkedin.android.pegasus.dash.gen.voyager.dash.relationships.invitation`
- `InvitationView` wraps display-ready fields plus nested `Invitation`
- `Invitation` has full metadata including `sharedSecret` required for actions

## Listing Sent Invitations

Checked live on 30-12-2026.

```
GET /voyager/api/voyagerRelationshipsDashSentInvitationViews?q=invitationType&invitationType=CONNECTION&start={N}&count={N}
```

A plain Dash REST finder, no `decorationId` needed. The answer has
`elements`, `metadata` and `paging` (`start` and `count`, no `total`).
`count=40` returned all 24 pending invitations, the number the web page
`/mynetwork/invitation-manager/sent/` showed under "People".

Each element (made-up values):

```json
{
  "invitationUrn": "urn:li:fsd_invitation:7000000000000000001",
  "cardActionTarget": "https://www.linkedin.com/in/jane-doe",
  "title": { "text": "Jane Doe" },
  "subtitle": { "text": "Engineer" },
  "sentTimeLabel": "Sent 1 week ago"
}
```

Differences from the received list: the URN sits directly on the element, not
under `invitation`, and there is no `sharedSecret` anywhere in the answer.

The older `relationships/sentInvitationViewsV2?q=invitationType&invitationType=CONNECTION`
still works too and returned the same 24. Its elements do have a
`sharedSecret`, and it is the word `dummy` on every one. It is also the only one
of the two that shows the note you sent: `invitation.message` holds the text,
and `invitation.customMessage` is true or false.

## Accepting an Invitation

### Endpoint

**Dash REST action**: `voyagerRelationshipsDashInvitations`

```
POST /voyager/api/voyagerRelationshipsDashInvitations/{invitation_urn}?action=accept
```

### Source

Discovered in `InvitationActionsRepository.Companion.buildInvitationActionRoute()`:

```java
public static String buildInvitationActionRoute(Urn urn, String str) {
    return RestliUtils.appendRecipeParameter(
        Routes.GROWTH_DASH_INVITATIONS.buildUponRoot()
            .buildUpon()
            .appendEncodedPath(urn.toString())
            .appendQueryParameter("action", str)
            .build(),
        "com.linkedin.voyager.dash.deco.relationships.InvitationInviterInfo-4"
    ).toString();
}
```

The `action` parameter can be: `accept`, `ignore`, `withdraw`, `reportSpam`.

### Request Body

```json
{
  "invitationType": "CONNECTION",
  "sharedSecret": "abcdef123456"
}
```

Checked live on 30-12-2026 with two real invitations, sent to the
percent-encoded invitation URN. Both were gone from the received list
afterwards and both people were in the connections list. The second one showed
up there only on a repeat request shortly after the accept, so a connection
missing right after an accept doesn't mean that the accept failed.

The answer (made-up IDs). Unlike the answer to a withdraw, it has no
`invitationState`:

```json
{
  "value": {
    "entityUrn": "urn:li:fsd_invitation:7000000000000000001",
    "genericInvitationType": "CONNECTION",
    "invitationId": 7000000000000000001,
    "invitationType": "RECEIVED",
    "inviterUrn": "urn:li:fsd_profile:ACoAAA...",
    "sharedSecret": "abcdef123456"
  }
}
```

Before 30-12-2026 the crate sent `invitationUrn` and `sharedSecret` to the
unencoded address. That request was never tried with a real invitation. It was
changed because a withdraw at the same address got HTTP 400 until it had
`invitationType` (see "Withdrawing"), and because a public project,
`eqrdev/extension`, accepts with exactly the two fields above.

The `sharedSecret` comes from the invitation list response. Both accepts sent
it; an accept without it was not tried.

### Withdrawing

Checked live on 30-12-2026 with one real invitation, which was gone from the
sent list afterwards.

```
POST /voyager/api/voyagerRelationshipsDashInvitations/{percent-encoded invitation URN}?action=withdraw

{ "invitationType": "CONNECTION" }
```

The answer (made-up IDs; `sharedSecret` really is that placeholder):

```json
{
  "value": {
    "entityUrn": "urn:li:fsd_invitation:7000000000000000001",
    "genericInvitationType": "CONNECTION",
    "genericInviterUnion": { "memberProfileUrn": "urn:li:fsd_profile:ACoAAA..." },
    "invitationId": 7000000000000000001,
    "invitationState": "WITHDRAWN",
    "invitationType": "SENT",
    "inviteeMember": "urn:li:fsd_profile:ACoAAA...",
    "inviterUrn": "urn:li:fsd_profile:ACoAAA...",
    "sharedSecret": "sharedSecret"
  }
}
```

The sender never gets a real shared secret (see the sent list above), so
withdraw can't need one. The web page `/mynetwork/invitation-manager/sent/`
has none either: its Withdraw button carries the invitation ID and the
invitee, and opens a confirmation dialog first (`WithdrawConfirmationDialog`).

The body `{"invitationUrn": "..."}`, the accept body without its secret, got
HTTP 400 on 30-12-2026 and the invitation stayed pending.

### Action Types

From `InvitationActionManager.ActionType` enum:
- `ACCEPT` -- accept the invitation
- `IGNORE` -- decline without notifying
- `REJECT` -- decline (may notify)
- `WITHDRAW` -- cancel a sent invitation
- `SEND` -- send a new invitation
- `BATCH_SEND` -- send multiple invitations

## Legacy Endpoints

The older REST endpoints are documented in `api_endpoint_catalog.md`:

| Endpoint | Method | Description |
|----------|--------|-------------|
| `relationships/invitations?start=N&count=N` | GET | List invitations |
| `relationships/invitations/{id}?action=accept` | POST | Accept (legacy) |
| `relationships/invitationViews?q=receivedInvitation` | GET | Invitation views |

These may still work but the international build has migrated to Dash/GraphQL.

## CLI Usage

```bash
# List pending invitations
linkedin-cli connections invitations
linkedin-cli connections invitations --count 20 --start 0 --json

# Accept an invitation (id and secret from the list output)
linkedin-cli connections accept 7312345678901234567 --secret "abcdef123456"

# List sent invitations, then withdraw one (id from the list output)
linkedin-cli connections sent
linkedin-cli connections withdraw 7312345678901234567
```
