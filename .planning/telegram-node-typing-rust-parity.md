# First actual Node typing route migration slice

Existing source path (not an assertion of live traffic): Messenger action
typing -> TelegramMirrorMessengerProvider.execute_local ->
TelegramQrOutboxAdapter.typing -> Node POST /typing
(deploy/telegram-qr-connector/server.mjs). Existing node route has
REMOVE_AFTER 2027-03-31; leave it and its current configuration intact
until Rust conformance passes. Legacy starts/stops typing via
messages.SetTyping, optional topMsgId, and rejects broadcast channels.
Provider Bool true is ephemeral command acceptance, never a message
read/delivery acknowledgement.

Pinned grammers-tl-types 0.11.0 (actual crate TL):
messages.setTyping#58943ee2 flags:# peer:InputPeer
top_msg_id:flags.0?int action:SendMessageAction = Bool;
sendMessageTypingAction#16bf744e = SendMessageAction;
sendMessageCancelAction#fd5ec8f5 = SendMessageAction;
channels.getChannels#a7f6bbb id:Vector<InputChannel> = messages.Chats.
See https://core.telegram.org/method/messages.setTyping.

New actual native effect implementation: typing::Intent loads the existing
immutable userio.messenger.v1 envelope and current exact account-bound
source message and thread; no new operation name/DTO. The actor reuses its
current account ownership and peer resolution; no second native session.
Intent constructs native SetTyping (pure mapping); execute uses an exact
channel identity lookup for megagroup eligibility (as QR resolves channel),
invokes the native typing/cancel operation once, and projects the same
existing Messenger result wrapper and receipt fields. Bool false or RPC
error does not report acceptance or authorize retry. This code never
marks read, writes a chat message or fabricates a provider message id.

TypingStored now connects to the existing common HTTP/JSON POST
/v1/execute operation typing, but only the verified native Client owner
with current read/reply grants, existing secure claim-journal configuration
and explicit operator opt-in USERIO_CONNECTOR_ENABLE_TYPING=1. No environment
or service configuration has been changed. GET /v1/capabilities adds the
existing typing name only under the same conditions. Verified synthetic
owners cannot activate the runtime route. Request/response format is
existing connector v1; no new public operation or permission.

The HTTP boundary checks the exact immutable core messenger_actions row
(user, action_id, request_id, full envelope, sending state) before a fresh
native submission. Reuse existing connector journal claim under typing:<id>
and digest of the exact input. Persist accepted receipt; replay returns that
historical acceptance without refreshing/canceling the current indicator.
Accepted core action without a connector receipt cannot generate a new
native write. Exact rejected-before-SetTyping errors release only the
pending claim; a dropped actor response after queue admission, Bool false
or native RPC failure does not authorize retry. Each new typing pulse has
its own existing core action ID. This is ephemeral acceptance, not
durable provider message/read state; no fabricated authoritative readback.

Cutover criteria: hosted exact Rust build and typing HTTP/actor fixtures
including one dispatch, known replay/unknown/non-submission, native direct
and group/megagroup/topic plus broadcast refusal. Registered Python
MessengerConnector fixture and unchanged Node route fixture must pass.
Then operator may explicitly enable a separate already-authorized registered
native account; verify same start/cancel response, no mark-read/message side
effect, no simultaneous legacy owner. On failure disable typing opt-in and
retain existing legacy route/config as rollback. Legacy Node /typing
REMOVE_AFTER 2027-03-31 remains the existing target; only remove its adapter
and route after all used account kinds have verified replacement parity
and no unregistered legacy traffic. No runtime or legacy removal here.

Scope inventory of other used Node routes: /resolve has native username
contact.resolve but phone fallback includes ImportContacts (actual
provider-side contact write), so don't pretend read-only username parity
replaces it. /reconcile has native history.refresh but mirror-specific scan
evidence and ingestion behavior remain. /send and /edit /react still have
message action parity requirements. /download has bounded native download
but media variants need same existing HTTP result. /admin has distinct
phase/admin scope. They are not removed by this typing slice.

Executed: exact source SQL fixture tests with synthetic stored message/
thread, incorrect owner/account/peer/source, revoked read/reply, deleted
source and unchanged DB bytes. Source parity assertions for native
SetTyping/start/cancel/topic/provider_read_acknowledged. Actual Python registered Messenger synthetic fixture 3/3 tests passed:
exact current core claim and wire/receipt start/cancel; same action replay
does not dispatch; dropped acceptance does not re-execute; pre-submission
refusal permits retry of same unchanged action. Message rows unchanged.
Actual Node route body executed with mock client in 2/2 tests:
start/cancel/topic, broadcast refusal, false ACK, foreign account.
Rust compiler absent on 88; added Rust mocked Invoker and HTTP journal
tests NOT EXECUTED. No real native
calls, no push/PR, no deployment and no #134 change.
