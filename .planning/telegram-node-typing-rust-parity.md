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

TypingStored actor command is implemented, but not reachable from common
HTTP dispatcher yet; server.rs/capability advertisements unchanged. Next
gate is hosted Rust compile plus synthetic native direct/group/topic and
broadcast refusal tests, current core MessengerConnector fixture with
same request_id, exact account/peer/thread/start-stop and accepted result,
and operator-controlled routing of a registered test account. Preserve
existing legacy route until both eligible native account types and failure
semantics match. No live activation or duplicate owner.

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
SetTyping/start/cancel/topic/provider_read_acknowledged. Rust compiler
absent on 88; added Rust mocked Invoker tests NOT EXECUTED. No real native
calls, no push/PR, no deployment and no #134 change.
