# Proposal: recover a workspace claim when its response is lost

This proposal requires API contract review. It changes no current access rule,
credential policy, service setting, or runtime.

## Problem

Claiming an available event returns a server-generated lease token and the event
sequence. The store keeps only the token hash. If the response is lost after
commit, the caller cannot derive the event sequence or recover the token from an
ordinary read. A new claim can lease a different event. Exposing lease tokens
through claim history would weaken the existing ownership boundary.

## Opt-in protocol

Keep the existing claim operation for legacy clients. Add an opt-in paired,
client-supplied request identifier and lease token. The client generates a
cryptographically random 32-byte token before the request. Use the existing
lease-token representation and validate its entropy-bearing encoding. Do not
log the token, return it from a generic read, or retain it in plaintext.

In the same existing BEGIN IMMEDIATE transaction as claim selection, claim
insertion and immutable attempt-log entry, maintain a receipt uniquely keyed by
authenticated user and request ID. Bind it to the exact worker ID, token hash,
claim filters, lease duration and an immutable result: event sequence, attempt
number and expiry, or explicit no-work. If that request ID exists, compare the
token hashes in constant time and require the identical request binding before
reading its receipt. A mismatch is a conflict, never a new claim.

A retry of the original request reads its existing receipt without leasing
another event. If its exact worker, token hash, attempt and expiry still identify
an active lease, return that event. Otherwise return its historical receipt
with its actual expired or completed state, not a new lease. A no-work receipt
stays no-work even if more events arrive. New work requires a new request ID.

This may be exposed through the same opt-in request replay or a separate
read-only exact request-status method that requires the original authenticated
scope and token proof. The existing generic claim log stays token-free. No new
credential privileges or broad user lookup are necessary.

## Acceptance tests (synthetic SQLite only)

- Two concurrent connections with the same request race to one event/attempt.
- Simulated response loss before commit: retry creates exactly one lease.
- Simulated response loss after commit: retry returns the original event and
  attempt; the client already possesses the token.
- A worker, request filter, user, or token mismatch cannot retrieve or change
  the original claim.
- Expired/reclaimed/completed attempts do not re-activate on retry.
- A no-work receipt cannot claim a subsequently arriving event.
- No raw token appears in the SQLite tables, generic read methods, logs, or
  errors. Existing clients and their permission requirements still work.
- Exact claim/audit readback remains separate from business-task completion.

A review should decide lifetime and storage policy for immutable request
receipts before enabling the protocol. Their identifiers must not be silently
recycled in a way that converts a delayed original request into a new lease.
