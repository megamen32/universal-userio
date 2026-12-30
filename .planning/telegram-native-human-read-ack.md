# Existing human read receipt migration

Actual source consumer: UserIOService.read_conversation, authorized web read
route in http_api.py:1543, originally always called telegram_outbox.acknowledge
-> adapters.py:778 -> Node /read (read-receipt.mjs). Even registered native
accounts would call the legacy owner, or fail if QR outbox absent. This is a
real migration gap separate from passive channels.read/history.

Registered branch now uses one distinct existing human operation on common
v1: read.ack, exact account/user conversation, stored non-outgoing message ID
and positive native cursor. No generic tool or shared permission change; same
existing web auth, auto-read/stealth and read capability. Native owner only,
read grant not send/reply, no new deployment flag. Unregistered route
unchanged and never used as fallback for registered account with missing or
failed capability. Local read state updates only when native receipt identity
and exact watermark verify. Current read_ack.rs source implements the
existing owner actor command and native HTTP route, not a deployed process.

Pinned TL grammers 0.11.0:
messages.readHistory#e306d3a peer:InputPeer max_id:int = messages.AffectedMessages;
channels.readHistory#cc104937 channel:InputChannel max_id:int = Bool;
messages.getPeerDialogs#e470bcfd peers:Vector<InputDialogPeer> = messages.PeerDialogs;
dialog.read_inbox_max_id. Use the exact account's native peer and one
ReadHistory command only when lower than requested cursor. Read same inbox
watermark after even a dropped response; >= maximum proves the monotonic
operation. No mention clearing, no fake ACK, no hidden replay. A failed
before-read cannot dispatch; insufficient after-read remains unconfirmed.
No unrecoverable unknown action state: a later explicit read can observe
already reached watermark; no write then. Ordinary API/MCP passive reads
never mark read.

Actual RED 3/4 tests before change (registered path dispatched legacy,
wrong receipt advanced local state; stealth/manual native request missing).
GREEN 4/4 actual registered Store/Service/Registry synthetic tests:
normal human read, passive+stealth no ACK, exact wrong/missing receipt
keeps local state/no fallback, legacy unregistered still works. Actual
Node read-receipt reference tests 2/2 pass (direct and channel, no mentions);
contact 7/7 and typing 3/3 pass. Literal native source SQL synthetic scope
fixture passes wrong user/account/peer/message, outgoing/deleted/revoked
and read-only DB byte preservation. Rust tests added for monotonic current/
lost ACK and scoped read-only cursor NOT EXECUTED; no compiler on 88.

Existing Node /read has no REMOVE_AFTER marker; do not invent an unrelated
date. Cutover: hosted exact compile/typed native direct/basic group/
channel GetPeerDialogs/ReadHistory conformance, provider false/dropped ACK
counter-read positive/negative, passive/stealth fixture, then authorized
registered test account exact read-watermark proof. Keep unregistered
compatibility until that account's owner has migrated. No old Node route
or helper removed here because the explicit unregistered consumer remains.
Deletion after operator confirms no remaining unregistered or external
legacy /read consumers, migrate Node test assertions to native and retain
historical rollback revision. No live action, activation, push or PR.
