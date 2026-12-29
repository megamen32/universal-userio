# Existing Node /download consumer retirement slice

Base: actual merged #134 main 9bb96f24aa4328b95f15089da6860004f86239d0.
Native connector already implements bounded download; HTTP raw attachments
and authoritative MCP download dispatch already select configured_download
for registered accounts. Two existing consumers still bypassed that
selection: UserIOService._download_ai_image (internal context images) and
UserIOMcpSurface._include_read_media (images in MCP read responses). Both
called TelegramChannelAdapter.download_for_ai -> old Node /download even
when the account was registered to Rust.

Changed both to existing configured_download, using the same exact local
attachment reference and index, 2 MiB/remaining byte bound, native existing
account owner, and existing media/digest validation. Internal AI uses the
exact owning UserPrincipal; MCP hydration receives the actual principal
from every dispatch path, including scoped and override, rather than the
surface's default owner. No account grant, new operation, capability,
native RPC or new provider implementation. A registered malformed or
unsupported response does not fall back to Node; unregistered compatibility
retains its existing adapter. Native index 0 bound remains: this is not a
claim that all legacy media/index variants have parity.

Removed the unreachable lower duplicate userio.channels.download body
from UserIOMcpSurface.dispatch (one duplicate branch, no existing feature
removed). Early dispatch delegates every permissible caller to
UserIOToolDispatcher, which already uses configured_download; meeting
recorder and messenger-account-only gates return before the lower body,
while scoped grants delegate with their principal. Exact owner and scoped
explicit download fixture verifies the authoritative path still works.

Executed RED: four of five source-level tests failed before change because
registered consumers returned the fake legacy bytes or used fallback.
GREEN: seven tests using real disposable SQLite Store, registered fake
connector and existing Service/MCP surfaces; exact internal AI and scoped
MCP image source, missing capability and bad SHA no legacy fallback,
unregistered retained, owner+scoped explicit download single dispatcher
and denied chat scope no native dispatch. Legacy Node media-peer and
attachment-response reference fixtures 4/4 passed. No real message/file,
network or runtime mutation. Existing Rust source unchanged, no new Rust
compiler requirement for this small migration.

Remaining deletion gate: Node /download itself and adapter helper still
serve unregistered legacy accounts, and full legacy media/index/size parity
needs real authorized conformance, so no Node runtime file/route deletion
in this slice. Existing HTTP raw attachment adapter removal target
2027-01-24 and duplicate stdio dispatch target 2027-01-31 remain; no new
date invented. Retire actual Node helper/route only after remaining
unregistered consumer usage is eliminated/verified and native replacement
can provide the established behavior. Unrelated adapters unchanged.
