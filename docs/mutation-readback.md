# Messenger mutation readback

The existing messenger_actions intent and proposed -> sending claim are the
write fence. Opted-in providers have a second journal, initialized atomically
with the claim. An ACK candidate is stored separately from the accepted
receipt. It does not drive projection or upload cleanup until verification.
No provider credentials or permissions are added.

Provider hooks:

* supports_mutation_readback(envelope) -> bool: pure, local capability check;
  explicitly return True only for covered operations.
* readback_mutation(envelope, candidate_or_none) -> dict | None: use an
  authoritative provider READ for the exact original account, target, action,
  payload, and native idempotency identity. Return the existing receipt shape
  only when positively matched. Absence from a bounded history page is not
  negative proof. None means no positive proof. Do not send from this method.
* Optional authoritative_mutation_ack(envelope, receipt) -> bool: explicit
  protocol-level proof of the effect even without a matching read (e.g. SMTP
  submission acceptance, NOT recipient delivery). The counter-read is
  attempted first; fallback is marked acknowledged, never verified.
* Optional retry_mutation(envelope): only for a provider with a guaranteed
  same-intent idempotency identity. readback_mutation may return
  {"outcome":"not_applied","account_ref":...,"action_id":...} only on
  affirmative native non-application proof. This permits exactly one
  journaled retry on the mutation's error path, using the original envelope.
  No retry is performed from the read-only status endpoint; no text-only or
  missing-history test suffices to establish non-application.

A persisted candidate is available as pending_receipt (not receipt);
reconciliation is pending until verification or explicit authoritative ACK.
Existing accepted receipts and legacy providers retain their semantics. This
core PR **does not claim complete provider coverage**; the adapters must opt in
only when actual native readback is implemented. Unsupported operations need
individual contracts; arbitrary remote API effects cannot have transactional
atomicity with a local SQLite database. This patch supplies the durable,
replay-safe mechanism, not a fictional provider guarantee.

## Background recovery

The existing runtime delivery-reconciliation worker also leases one due
direct-message intent per iteration. A write claim owns the initial lease;
manual status reads and worker reads share the same durable lease, so they
do not concurrently poll the same provider. A crash releases ownership by
expiry (120 seconds); checks back off from 5 seconds to a capped two hours.
Ready or legacy rows are not polled. A provider with authoritative eventual
read support can finish without a user opening status. A read failure never
changes the original ACK into failure.

Only a newly persisted, unscoped approval can opt into a background retry:
current tenant, account, send policy, source snapshot and route are rechecked
after a positive native non-application proof. Revocable/scoped token
approvals, old journal rows, held questions and sensitive admin operations
are read-only in the background. The provider must implement the same-intent
idempotent retry contract and the durable single retry claim still applies.
A successful provider acknowledgement may not prove downstream delivery.
