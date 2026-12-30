# Trusted verification receipt for the standalone read runtime

Status: required integration seam, not an implemented authentication adapter.
The native read service must remain unready until the existing trusted
verification boundary (or an independently reviewed native replacement)
supplies this fact. A bare authenticated principal is not sufficient.

## Existing evidence

The existing Python HTTP handler resolves a principal and enforces the outer
credential-scope gates before its route-specific read capability and selection
checks. The principal DTO contains identity and restriction flags, but does
not retain the origin of the verified decision.

The in-memory acceptance fixture
`tests/test_native_principal_origin_reference.py` invokes the actual existing
verifier on isolated fictional facts without a socket or provider. It shows
that a verified interactive owner session and a verified trusted proxy
resolution for that owner yield equal principal DTOs despite originating from
different verification branches. A service principal and a restricted token
retain their explicit restriction flags. Existing outer gate behavior is
checked without mocking the principal verifier.

Thus owner role or principal equality alone cannot establish the existing
direct-owner route fact used in the private Rust read service.

## Required trusted seam

The verifier must return an origin-qualified immutable result, not a new
client-provided identity, and retain:

1. The actual verified source category and principal restrictions. Unsupported
   legacy, scoped, proxy or service decisions remain explicit refusals for the
   current direct-owner-only native adapter.
2. The actual ordered outer admission/refusal result for this request.
3. For an admitted direct owner only, the already-verified owner's identity
   and existing authoritative capability snapshot.
4. The exact method, raw request target, decoded query and route selection
   already bound by the existing verifier.

Do not include credentials, session material, or caller assertions in this
receipt. It must remain a trusted internal typed value, not a serializable
public interface or a substitute verifier. Missing provenance, unavailable
verification, mismatched request scope, and unsupported principals must not
yield a default owner or grant read/send rights.

The existing Rust `VerifiedReadDecision` and `VerifiedRawReadFact` are the
private consumers. Their refusal tests already require missing/unsupported
authority to refuse before storage. The next acceptance gate must prove
that a bare or origin-erased principal cannot produce the admitted direct
owner fact. It must also prove the real verifier supplies that fact for an
actual valid direct-owner route; synthetic declarations alone cannot establish
standalone readiness.

No change to the Python verifier, credential handling, capability policy,
or Rust admission interface is proposed in this fixture.
