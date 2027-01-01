# Hide chats for an individual MCP connection

The owner can exclude canonical UserIO conversation IDs from one authenticated
connection without disabling ordinary source-bound replies to other chats. No
display-name, chat title, provider username or account-name matching is used.

## Identity and safe configuration

1. From each of the **actual** MCP connections (the direct connection and the
   connection reached through a gateway such as BezHands), invoke
   `userio.connection.get` with no arguments. A full authenticated connection
   returns its opaque `connection_id`, and an OAuth connection also returns its
   `client_id`. These are identifiers, not credentials. The same OAuth client
   registration may be used for several users or several separate grants, so
   never substitute a client ID, display name, account name or the ID observed
   from a different connection. A new authorization grant receives a new ID;
   rotating its refresh token keeps the same ID.
2. With a separate, unrestricted **personal login** (not the OAuth bearer or a
   service credential), use `GET /v1/oauth-connections`. The response contains
   only that user's grant identities, current policy and active token counts,
   never token values or hashes. Compare the exact IDs returned in step 1.
   For a named personal token instead, use the existing
   `GET /v1/personal-tokens` and compare the token ID returned by the tool.
3. Identify the canonical conversation IDs privately using the owner's
   existing unrestricted view. Record only those IDs in the user's private
   settings; do not put chat titles, IDs, login tokens or connector credentials
   in a public issue or PR. If a conversation identity or the connection
   mapping is unknown, stop rather than guessing.
4. Save the list with the existing authenticated management API:
   `POST /v1/oauth-connections/<connection_id>/hidden-chats` with JSON
   `{"hidden_chats":["<canonical-id>"]}`. For named personal tokens use
   `POST /v1/personal-tokens/<token-id>/hidden-chats`. Repeat only for each
   separately identified connection. An empty list clears that connection's
   exclusions. Do not copy one policy to every client of an owner.
5. On each connection verify list, search, exact chat/message read, and a known
   visible chat's ordinary operations, alongside an unaffected control
   connection. Do not send messages or place calls merely to verify this
   setting; use a synthetic test environment or an explicitly authorized test
   account. The next authenticated request reads the saved policy; no restart
   is needed. Refresh must preserve the same connection ID and deny the same
   hidden chats. Do not remove any separate instruction or legacy restriction
   until each intended direct/gateway connection has passed the real check.

## OAuth grants and legacy records

A policy belongs to one owner/client/authorization grant family and survives
refresh. Existing personal token policies remain on the existing token record.
Old OAuth rows have no reliable historical family ID; their per-token hidden
lists are preserved individually, not combined across a shared client group.
An old group with multiple active refresh grants or multiple active access
tokens is not configurable. If any old token in the group had a restriction,
a pre-family refresh is refused rather than silently dropping the policy or
propagating it to unrelated grants. The owner can explicitly configure a sole,
unambiguous active legacy grant, which promotes it to a stable family; otherwise
the owner must identify and reauthorize the intended connection before applying
its policy. Reauthorization is a new grant, not a refresh and not automatically
restricted. Do not automatically reauthorize a connection with an unknown
delivery outcome or attach a legacy policy to a new grant by name.

## Allowed and denied operations

A non-read-only hidden-chat credential retains the normal approved draft/send
and source-bound messenger reply/edit/media flow in known visible chats, under
the original user/account/capability/route grants. Direct numeric Telegram
calls and exact Matrix room calls can use the existing call manager only when
the account and canonical chat have a single known match; Matrix verifies the
two participants in its ordinary runtime. Call receipts and stop are checked
against the same visible chat. Hidden and absent targets are indistinguishable.
Account-wide operations, unbound contact resolution, meeting creation, sharing,
and unsupported targets are not admitted through this filtered credential.
General REST mutations remain denied rather than relying on an incomplete
route-specific policy; use the audited MCP operations.

A native authentication replacement must enforce the same credential and
connection policy before replacing the current Python auth boundary. The private
native stored-bearer candidate now binds the current owner/client/family and
fails closed for any effective nonempty or malformed hidden list; its receipt
is invalidated if the family or effective visibility changes. It remains
unactivated: native refresh-family issuance and native hidden-chat route
filtering are not qualified by these tests. This change does not qualify an
alternative native authentication route. The inert native web-session and ticket
candidates also refuse linked credentials rather than infer an unrestricted
browser principal. Their old unlinked-ticket fixture is not authorization for
the HTTP bridge, which now requires recorded lineage. Do not roll back
to a binary that lacks connection-policy enforcement while an affected
connection is in use. Preserve the existing restrictions and obtain the owner's
approval for any revocation/reconnection needed for recovery.

No live configuration or real communications are performed by the source
tests or this procedure's automated validation.

## Derived credentials and browser sessions

A configurable OAuth or named personal credential cannot create independent
personal credentials or change their permissions, create other UserIO users,
configure an outbound webhook, or create persistent cross-profile grants.
Use a separately authenticated personal login for credential management; the
ordinary existing visible-chat operations remain available.

The existing one-use PKCE web bridge records the issuing token's internal ID
on its ticket and resulting browser session. The session rechecks the exact
origin, owner, current credential restrictions and read capability on each
request. An unambiguous OAuth family may maintain the browser session through
access-token rotation while a refresh grant of that same family is active;
this does not extend bearer access-token expiry. An ambiguous legacy family
is tied only to its original token. Revoking the originating token or expiring
the whole grant invalidates the derived session; it cannot authorize another
OAuth grant, mint independent credentials or impersonate interactive approval.

A pending old bridge ticket without lineage cannot redeem at the HTTP route.
Already-issued historical browser cookies have no recorded distinction between
direct sign-in and bridge sign-in. The migration does not guess that history
or revoke unrelated sign-ins. Before claiming live isolation, the owner must
identify and invalidate/reissue any prior derived sessions and independent
credentials for the affected connection (or wait for the old web sessions to
expire), then recheck the selected direct and gateway connections. Previously
exported data cannot be recovered by applying a new policy. No automatic
revocation of unrelated users, tokens, shares or sessions is part of this PR.
