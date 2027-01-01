"""Declarative MCP tool catalog and capability policy."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any

from .mcp_annotations import tool_annotations
from .account_onboarding import ACCOUNT_ADD_PROVIDERS


@dataclass(frozen=True, slots=True)
class ToolSpec:
    """One stable MCP tool declaration."""

    name: str
    description: str
    input_schema: dict[str, Any]

    def as_dict(self) -> dict[str, Any]:
        result = {"name": self.name, "description": self.description, "inputSchema": self.input_schema}
        result["annotations"] = tool_annotations(self.name)
        if self.name == "search":
            result["outputSchema"] = {"type": "object", "properties": {"results": {"type": "array", "items": {"type": "object", "properties": {"id": {"type": "string"}, "title": {"type": "string"}, "url": {"type": "string"}}, "required": ["id", "title", "url"]}}}, "required": ["results"]}
        elif self.name == "fetch":
            result["outputSchema"] = {"type": "object", "properties": {"id": {"type": "string"}, "title": {"type": "string"}, "text": {"type": "string"}, "url": {"type": "string"}, "metadata": {"type": "object"}}, "required": ["id", "title", "text", "url"]}
        return result


def schema(
    properties: dict[str, Any], required: list[str] | None = None
) -> dict[str, Any]:
    """Build a strict object schema for one tool input."""

    return {
        "type": "object",
        "properties": properties,
        "required": required or [],
        "additionalProperties": False,
    }


CHANNEL_SCHEMA = {
    "type": "string",
    "enum": ["mail", "gmail", "telegram", "whatsapp", "matrix", "vk", "sms", "chatgpt", "max", "yandex", "dion"],
}
IGNORED_CHATS_SCHEMA = {
    "type": "array",
    "items": {"type": "string"},
    "maxItems": 100,
}


ACCOUNT_ADD_SPEC = ToolSpec(
    "userio.accounts.add",
    "Get a stable self-service link to add or reconnect an account. Show login_url to the user; "
    "they sign in to their UserIO profile and finish provider authorization in the browser. "
    "Telegram QR codes refresh on that page. Do not ask for passwords, login codes or session "
    "tokens in chat. The tool does not connect an account by itself; use userio.accounts.list "
    "after the user finishes. Service credentials may obtain this public link; account management "
    "still requires personal browser login. Omit provider to open the provider picker.",
    schema({"provider": {"type": "string", "enum": list(ACCOUNT_ADD_PROVIDERS)}}),
)


TOOL_SPECS = (
    ToolSpec("userio.connection.get", "Identify this authenticated connection without exposing credentials or hidden chats.", schema({})),
    ACCOUNT_ADD_SPEC,
    ToolSpec("search", "Search automatically eligible user messages across UserIO channels.", schema({"query": {"type": "string", "minLength": 1, "maxLength": 256}}, ["query"])),
    ToolSpec("fetch", "Fetch the exact automatically eligible message returned by search.", schema({"id": {"type": "string", "minLength": 1, "maxLength": 2048}}, ["id"])),
    ToolSpec(
        "userio.channels.list",
        "List this user's chats across connected channels, or search their retained history when a search query is given. "
        "Read chats from the MCP CallToolResult `structuredContent.chats` array (or `chats` if your client unwraps it); "
        "do not assume `chats` is a top-level property on the MCP wrapper.",
        schema(
            {
                "channel": CHANNEL_SCHEMA,
                "limit": {"type": "integer", "minimum": 1, "maximum": 100},
                "ignored_chats": IGNORED_CHATS_SCHEMA,
                "search": {"type": "string", "minLength": 2, "maxLength": 256},
                "scope": {"type": "string", "enum": ["conversation", "message"]},
                "mode": {"type": "string", "enum": ["text", "semantic", "hybrid"]},
                "match_type": {"type": "string", "enum": ["all", "exact", "fuzzy"]},
                "offset": {"type": "integer", "minimum": 0},
                "conversation_ids": {
                    "type": "array", "items": {"type": "string", "maxLength": 128}, "maxItems": 100,
                },
                "account_ref": {"type": "string", "maxLength": 128},
            }
        ),
    ),
    ToolSpec(
        "userio.channels.search",
        "Search this user's chats and retained message history by name, text, conversation id or message id. "
        "The same core as the web search: scope=conversation returns one row per chat, scope=message returns one "
        "row per matching message with a deep link. Read the rows from `structuredContent.results` and pass a found "
        "conversation_id to userio.channels.read.",
        schema(
            {
                "query": {"type": "string", "minLength": 2, "maxLength": 256},
                "conversation_id": {"type": "string", "maxLength": 128},
                "message_id": {"type": "string", "maxLength": 256},
                "channel": CHANNEL_SCHEMA,
                "scope": {"type": "string", "enum": ["conversation", "message"]},
                "mode": {"type": "string", "enum": ["text", "semantic", "hybrid"]},
                "match_type": {"type": "string", "enum": ["all", "exact", "fuzzy"]},
                "account_ref": {"type": "string", "maxLength": 128},
                "conversation_ids": {
                    "type": "array", "items": {"type": "string", "maxLength": 128}, "maxItems": 100,
                },
                "limit": {"type": "integer", "minimum": 1, "maximum": 100},
                "offset": {"type": "integer", "minimum": 0},
                "ignored_chats": IGNORED_CHATS_SCHEMA,
            }
        ),
    ),
    ToolSpec(
        "userio.channels.export",
        "Export one user-owned chat as a Markdown file: every message with its author, direction and time, "
        "voice messages marked as transcribed speech with the stored transcript, replies marked, and media "
        "only when include_images is true. The result carries the file path, the authenticated download path "
        "and a bounded preview, so the chat is read from the file instead of paged into the conversation.",
        schema(
            {
                "conversation_id": {"type": "string", "maxLength": 128},
                "include_images": {"type": "boolean", "default": False},
                "since": {"type": "number"},
                "until": {"type": "number"},
                "max_messages": {"type": "integer", "minimum": 1, "maximum": 50000, "default": 20000},
            }
        ),
    ),
    ToolSpec(
        "userio.contacts.resolve",
        "Resolve a contact that is not in the history yet into a peer the account can write to: a Telegram username "
        "or phone number, a phone number for SMS or WhatsApp, a mail address, a VK profile or link, or a Yandex "
        "user id. The answer names the account, the channel and the provider-native peer, so the next call can write "
        "to it. Nothing is sent to the contact here. A Telegram identifier needs the connector's own live session: "
        "when that session is down the answer carries code connector_unreachable or account_not_connected, and "
        "userio.messenger.capabilities reports first_contact.supported=false for the same account. Registered Rust Telegram accounts resolve usernames only; telephone-number lookup is unsupported and never falls back to the retired connector.",
        schema(
            {
                "account_ref": {"type": "string", "maxLength": 128},
                "identifier": {"type": "string", "minLength": 1, "maxLength": 256},
            },
            ["account_ref", "identifier"],
        ),
    ),
    ToolSpec(
        "userio.channels.read",
        "Read one user-owned chat or message. Exact stored task-reply matches may include task_reply_association metadata; unresolved replies are never inferred and this metadata grants no send authority. Image attachments are returned as MCP image blocks by default (up to 4 images / 4 MiB); set include_images=false to opt out. Audio bytes are not sent: the result states whether a transcript reached the model.",
        schema(
            {
                "channel": CHANNEL_SCHEMA,
                "chat_id": {"type": "string"},
                "message_id": {"type": "string"},
                "before_id": {"type": "integer", "minimum": 1, "maximum": 2147483647},
                "history_limit": {"type": "integer", "minimum": 1, "maximum": 100},
                "ignored_chats": IGNORED_CHATS_SCHEMA,
                "include_images": {"type": "boolean", "default": True},
            }
        ),
    ),
    ToolSpec(
        "userio.channels.download",
        "Download a Telegram, MAX or DION attachment as base64 or MCP content. Documents use Firecrawl AnyDoc; videos return up to four key frames and a transcript. Set include_images=false to omit image/frame bytes.",
        schema({"file_ref": {"type": "string"},
                "attachment_index":{"type":"integer","minimum":0,"maximum":7,"default":0},
                "mode":{"type":"string","enum":["base64","mcp_resource"],"default":"base64"},
                "include_images":{"type":"boolean","default":True}}, ["file_ref"]),
    ),
    ToolSpec(
        "userio.workspace.poll",
        "Poll durable inbound events after a user-scoped cursor without marking messages seen.",
        schema(
            {
                "after": {"type": "integer", "minimum": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": 100},
            }
        ),
    ),
    ToolSpec(
        "userio.workspace.claim",
        "Atomically lease the oldest available inbound event to this worker.",
        schema({
            "worker_id": {"type": "string", "minLength": 1, "maxLength": 128},
            "lease_seconds": {"type": "integer", "minimum": 30, "maximum": 3600},
            "after": {"type": "integer", "minimum": 0},
            "telegram_direct_only": {"type": "boolean"},
        }, ["worker_id"]),
    ),
    ToolSpec(
        "userio.workspace.renew",
        "Renew an active workspace event lease owned by this worker.",
        schema({
            "event_seq": {"type": "integer", "minimum": 1},
            "worker_id": {"type": "string", "minLength": 1, "maxLength": 128},
            "lease_token": {"type": "string"},
            "lease_seconds": {"type": "integer", "minimum": 30, "maximum": 3600},
        }, ["event_seq", "worker_id", "lease_token"]),
    ),
    ToolSpec(
        "userio.workspace.complete",
        "Mark an owned workspace event lease done after successful processing.",
        schema({
            "event_seq": {"type": "integer", "minimum": 1},
            "worker_id": {"type": "string", "minLength": 1, "maxLength": 128},
            "lease_token": {"type": "string"},
            "detail": {"type": "string", "maxLength": 2000},
        }, ["event_seq", "worker_id", "lease_token"]),
    ),
    ToolSpec(
        "userio.workspace.fail",
        "Record a failed attempt and immediately release the event for another worker.",
        schema({
            "event_seq": {"type": "integer", "minimum": 1},
            "worker_id": {"type": "string", "minLength": 1, "maxLength": 128},
            "lease_token": {"type": "string"},
            "detail": {"type": "string", "maxLength": 2000},
        }, ["event_seq", "worker_id", "lease_token"]),
    ),
    ToolSpec(
        "userio.workspace.claim_log",
        "Read the durable claim status and attempt log for one inbound event.",
        schema({"event_seq": {"type": "integer", "minimum": 1}}, ["event_seq"]),
    ),
    ToolSpec(
        "userio.workspace.exclusions.list",
        "List chats excluded from all automatic workspace claims.",
        schema({}),
    ),
    ToolSpec(
        "userio.workspace.exclusions.add",
        "Exclude a known chat from automatic claims without deleting its messages.",
        schema({
            "conversation_id": {"type": "string", "minLength": 1, "maxLength": 128},
            "reason": {"type": "string", "maxLength": 500},
        }, ["conversation_id"]),
    ),
    ToolSpec(
        "userio.workspace.exclusions.remove",
        "Remove a chat from the automatic-claim exclusion list.",
        schema({
            "conversation_id": {"type": "string", "minLength": 1, "maxLength": 128},
        }, ["conversation_id"]),
    ),
    ToolSpec("userio.workspace.policy.get", "Read automatic processing defaults and revision.", schema({})),
    ToolSpec("userio.workspace.policy.set_default", "Set the automatic processing default for future arrivals of one kind.", schema({
        "conversation_kind": {"type": "string", "enum": ["direct", "group", "channel", "unknown", "telegram_bot"]},
        "enabled": {"type": "boolean"},
    }, ["conversation_kind", "enabled"])),
    ToolSpec("userio.workspace.policy.telegram_bots.set", "Enable or disable future Telegram bot-authored notifications, including bot dialogs and allowed groups.", schema({
        "enabled": {"type": "boolean"},
    }, ["enabled"])),
    ToolSpec("userio.workspace.policy.chats.list", "Search known chats by account, peer, title, kind, or rule (at most 200 per page).", schema({
        "source": {"type": "string"}, "account_ref": {"type": "string"},
        "peer_id": {"type": "string"},
        "conversation_kind": {"type": "string", "enum": ["direct", "group", "channel", "unknown", "telegram_bot"]},
        "action": {"type": "string", "enum": ["allow", "ignore", "inherit"]},
        "query": {"type": "string", "maxLength": 128},
        "limit": {"type": "integer", "minimum": 1, "maximum": 200},
        "offset": {"type": "integer", "minimum": 0, "maximum": 100000},
    })),
    ToolSpec("userio.workspace.policy.chats.set", "Set a known chat to allow, ignore, or inherit.", schema({
        "conversation_id": {"type": "string", "minLength": 1, "maxLength": 128},
        "action": {"type": "string", "enum": ["allow", "ignore", "inherit"]},
        "reason": {"type": "string", "maxLength": 500},
    }, ["conversation_id", "action"])),
    ToolSpec("userio.workspace.policy.evaluate", "Explain automatic processing for one known chat.", schema({
        "conversation_id": {"type": "string", "minLength": 1, "maxLength": 128},
    }, ["conversation_id"])),
    ToolSpec("userio.workspace.triage.get", "Read this user's importance-triage thresholds.", schema({})),
    ToolSpec("userio.workspace.triage.set", "Set user-scoped importance-triage thresholds.", schema({
        "enabled": {"type": "boolean"},
        "threshold": {"type": "number", "minimum": 0, "maximum": 1},
        "min_confidence": {"type": "number", "minimum": 0, "maximum": 1},
    })),
    ToolSpec("userio.workspace.triage.feedback", "Record importance feedback for one completed triage.", schema({
        "event_seq": {"type": "integer", "minimum": 1},
        "request_id": {"type": "string", "minLength": 1, "maxLength": 128},
        "label": {"type": "string", "enum": ["important", "not_important", "ignore_chat"]},
    }, ["event_seq", "request_id", "label"])),
    ToolSpec(
        "userio.users.create",
        "Owner only: create a user and return one token once.",
        schema(
            {"username": {"type": "string"}, "password": {"type": "string"}},
            ["username", "password"],
        ),
    ),
    ToolSpec(
        "userio.inbox.list_new",
        "Compatibility alias: list this user's unread messages. Exact stored task-reply matches may include task_reply_association metadata; unresolved replies are never inferred and this metadata grants no send authority.",
        schema(
            {
                "limit": {"type": "integer", "minimum": 1, "maximum": 100},
                "channel": CHANNEL_SCHEMA,
                "ignored_chats": IGNORED_CHATS_SCHEMA,
            }
        ),
    ),
    ToolSpec(
        "userio.conversation.get",
        "Compatibility alias: read a conversation. Exact stored task-reply matches may include task_reply_association metadata; unresolved replies are never inferred and this metadata grants no send authority.",
        schema(
            {
                "conversation_id": {"type": "string"},
                "ignored_chats": IGNORED_CHATS_SCHEMA,
            },
            ["conversation_id"],
        ),
    ),
    ToolSpec(
        "userio.message.mark_seen",
        "Mark one user-owned message as seen.",
        schema(
            {"source": {"type": "string"}, "message_id": {"type": "string"}},
            ["source", "message_id"],
        ),
    ),
    ToolSpec("userio.draft.status",
        "Read the exact local draft, including current attachment upload IDs, after prepare, update or delete. "
        "Use the original request_id after a lost prepare response, or draft_id otherwise. Never sends.",
        schema({"conversation_id":{"type":"string"},"draft_id":{"type":"string"},
                "request_id":{"type":"string","minLength":16,"maxLength":80}},["conversation_id"])
        | {"oneOf":[{"required":["draft_id"]},{"required":["request_id"]}]}),
    ToolSpec(
        "userio.draft.update",
        "Edit a proposed user-owned draft.",
        schema(
            {"draft_id": {"type": "string"}, "body": {"type": "string"}},
            ["draft_id", "body"],
        ),
    ),
    ToolSpec(
        "userio.draft.delete",
        "Delete a local unsent/rejected draft.",
        schema({"draft_id": {"type": "string"}}, ["draft_id"]),
    ),
    ToolSpec(
        "userio.draft.reconcile_delivery",
        "Read original provider receipt for a claimed delivery; never resend an unknown attempt.",
        schema(
            {
                "draft_id": {"type": "string"},
                "confirm": {"type": "boolean"},
                "expected_text": {"type": "string"},
                "expected_chat_id": {
                    "type": "string",
                    "description": "Exact stored draft conversation_id.",
                },
                "expected_attachments": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Must be empty for text-only drafts.",
                },
                "provider_history": {
                    "type": "boolean",
                    "description": "Read the provider's own history when the connector journal "
                                   "cannot speak about an older attempt.",
                },
                "connector_available_since": {
                    "type": "number",
                    "description": "Unix time from which the Telegram connector was able to "
                                   "serve again. Required for the provider-history resolution.",
                },
            },
            ["draft_id", "confirm", "expected_text", "expected_chat_id", "expected_attachments"],
        ),
    ),
    ToolSpec(
        "userio.conversation.delete_local",
        "Delete only the local conversation copy.",
        schema(
            {
                "conversation_id": {"type": "string"},
                "confirm": {"type": "boolean"},
            },
            ["conversation_id", "confirm"],
        ),
    ),
    ToolSpec("userio.accounts.list", "List this user's connected accounts.", schema({})),
    ToolSpec(
        "userio.ai.propose",
        "Opt-in: create AI draft variants.",
        schema(
            {
                "conversation_id": {"type": "string"},
                "source": {"type": "string"},
                "message_id": {"type": "string"},
                "sender": {"type": "string"},
                "body": {"type": "string"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 3},
            },
            ["conversation_id", "source", "message_id", "sender", "body"],
        ),
    ),
)


_ENTITIES = {'type':'array','maxItems':100,
    'description':'Optional styles over the exact text: bold, italic, link (with url) or quote. Offset and length '
                  'count UTF-16 units. A connector that cannot show them, or a broken span, sends plain text.',
    'items':{'type':'object','additionalProperties':False,'required':['type','offset','length'],
        'properties':{'type':{'type':'string','enum':['bold','italic','link','quote']},
            'offset':{'type':'integer','minimum':0},'length':{'type':'integer','minimum':1},
            'url':{'type':'string','maxLength':2048}}}}
def _profile_file(types, maximum, extra, required):
    return schema({'data_base64':{'type':'string','maxLength':maximum},'sha256':{'type':'string','pattern':'^[0-9a-f]{64}$'},
                   'mime_type':{'type':'string','enum':types}, **extra}, ['data_base64','sha256','mime_type',*required])


_SHOWCASE_FIELDS = {
    'birthday':schema({'day':{'type':'integer','minimum':1,'maximum':31},'month':{'type':'integer','minimum':1,'maximum':12},
                       'year':{'type':'integer','minimum':1,'maximum':9999}},['day','month']),
    'story':_profile_file(['image/jpeg','image/png','image/webp','video/mp4'],14_000_000,
                          {'caption':{'type':'string','maxLength':200},'keep':{'type':'boolean'}},[]),
    'music':_profile_file(['audio/mpeg','audio/mp4'],14_000_000,
                          {'title':{'type':'string','minLength':1,'maxLength':128},'performer':{'type':'string','minLength':1,'maxLength':128},
                           'seconds':{'type':'integer','minimum':1,'maximum':86400}},['title','performer','seconds']),
    'remove_birthday':{'type':'boolean','enum':[True]},'remove_story_ref':{'type':'string'},'remove_music_ref':{'type':'string'},
}
_ACCOUNT_FIELDS = {
    'account_ref': {'type':'string'}, 'peer_ref': {'type':'string'}, 'conversation_id': {'type':'string'},
    'request_id': {'type':'string'}, 'query': {'type':'string'}, 'limit': {'type':'integer','minimum':1,'maximum':100},
}
MESSENGER_SPECS = (
    ToolSpec('userio.messenger.account_read',
        'Account-wide connector operations. Use peer_ref or conversation_id for chat reads. Persist next_cursor for account_events (after integer) or history_page (cursor string). Reconcile by original request_id: sent, absent (provably not submitted) or unknown. conversation names the known chat of a peer_ref. own_profile is what people see on this account itself, with the limits of its texts; own_showcase is its birthday, stories and profile music.',
        schema({**_ACCOUNT_FIELDS, 'operation':{'type':'string','enum':['flags','account_events','reconcile','history_page','search_groups','profile','conversation','own_profile','own_showcase']},
            'identifier': {'type':'string'}, 'after':{'type':'integer','minimum':0},'cursor':{'type':'string'}},['account_ref','operation'])),
    ToolSpec('userio.messenger.account_write',
        'Confirm one mutation. Join with original search query, delete own message by message_ref, forward original {peer_ref,message_ref} with text, or set_profile of this account: any of display_name, about, photo (JPEG) and remove_photo_ref; repeating it with the same request_id is safe. set_showcase changes exactly one of birthday, story (seen by everybody for 24 hours, with keep it stays in the profile) and music of this account, or takes one off by its ref; repeating it with the same request_id is safe. Do not repeat other unknown effects.',
        schema({**_ACCOUNT_FIELDS,'operation':{'type':'string','enum':['join_group','delete_own','forward','set_profile','set_showcase']},
            'message_ref':{'type':'string'},'confirm':{'type':'boolean'},'text':{'type':'string'},'entities':_ENTITIES,
            'display_name':{'type':'string'},'about':{'type':'string'},'remove_photo_ref':{'type':'string'},
            'photo':schema({'data_base64':{'type':'string','maxLength':1_000_000},'sha256':{'type':'string','pattern':'^[0-9a-f]{64}$'}},['data_base64','sha256']),
            **_SHOWCASE_FIELDS,
            'original':schema({'peer_ref':{'type':'string'},'message_ref':{'type':'string'}},['peer_ref','message_ref'])},
            ['account_ref','operation','request_id','confirm'])),
    ToolSpec('userio.messenger.has_contacted',
        'Check one direct contact conversation or strictly typed Telegram username for historical outgoing. Username requires refresh=true and account-wide read scope; provider username READ and local projection only, never phone import. Metadata only; no sends or read ACK. '
        'CONTACTED needs outgoing evidence; NOT_CONTACTED needs certified complete accessible scope; otherwise UNKNOWN. Other accounts/channels and deleted history are excluded.',
        schema({'account_ref':{'type':'string'}, 'conversation_id':{'type':'string'},
                'telegram_username':{'type':'string','pattern':r'^@?[A-Za-z][A-Za-z0-9_]{4,31}$'},
                'limit':{'type':'integer','minimum':1,'maximum':100,'default':100},
                'max_pages':{'type':'integer','minimum':1,'maximum':10,'default':5},
                'refresh':{'type':'boolean','default':False}}, ['account_ref'])
                | {'oneOf':[{'required':['conversation_id']},{'required':['telegram_username']}]}),
    ToolSpec('userio.messenger.upload',
        'Stage a private file for one source-bound approved send. Telegram uses the selected account upload limit; other providers use their published limit. Bytes expire after 900s. No send, URLs or local paths. Returns upload_id and metadata only.',
        schema({'account_ref':{'type':'string'},'conversation_id':{'type':'string'},'source_message_id':{'type':'string'},
                'filename':{'type':'string','maxLength':128},'mime_type':{'type':'string','maxLength':128},
                'data_base64':{'type':'string'},'sha256':{'type':'string','pattern':'^[0-9a-f]{64}$'},
                'request_id':{'type':'string','minLength':16,'maxLength':128}},
               ['account_ref','conversation_id','source_message_id','filename','mime_type','data_base64','sha256','request_id'])),
    ToolSpec('userio.messenger.upload_status',
        'Read the original private staged file by exact account, conversation, source and request_id. '
        'Returns absent, staged, bound, expired, consumed or expired_or_consumed and matching metadata; never uploads or sends.',
        schema({'account_ref':{'type':'string'},'conversation_id':{'type':'string'},
                'source_message_id':{'type':'string'},'request_id':{'type':'string','minLength':16,'maxLength':128}},
               ['account_ref','conversation_id','source_message_id','request_id'])),
    ToolSpec('userio.messenger.events',
        'Poll account-scoped live incoming sources without read ACK. Omit after to initialize at current head without historical dispatch. Persist next_cursor; history/recovery is excluded.',
        schema({'account_ref':{'type':'string'},'after':{'type':'integer','minimum':0},
                'limit':{'type':'integer','minimum':1,'maximum':100}},['account_ref'])),
    ToolSpec('userio.messenger.media',
        'Read bounded actual media/ASR through the account provider. Return bytes/transcript or explicit unavailable, never infer from a sticker label.',
        schema({'account_ref':{'type':'string'},'conversation_id':{'type':'string'},'message_id':{'type':'string'},
                'attachment_index':{'type':'integer','minimum':0,'maximum':7}},['account_ref','conversation_id','message_id'])),
    ToolSpec('userio.messenger.resolve',
        'Resolve one exact actual provider source into the owned UserIO account. No fake conversations, sends or read ACK.',
        schema({'account_ref':{'type':'string'},'peer_id':{'type':'string'},'provider_message_id':{'type':'string'}},
               ['account_ref','peer_id','provider_message_id'])),
    ToolSpec('userio.messenger.capabilities',
        'Discover effective account/provider/credential operations; unsupported actions are explicit.',
        schema({'account_ref':{'type':'string'}}, ['account_ref'])),
    ToolSpec('userio.messenger.history',
        'Read a bounded stored page without provider refresh or read ACK; preserve author/source/thread and opaque provider IDs.',
        schema({'account_ref':{'type':'string'},'conversation_id':{'type':'string'},
                'limit':{'type':'integer','minimum':1,'maximum':100}, 'cursor':{'type':'string','maxLength':1024},
                'refresh':{'type':'boolean','default':False}},
               ['account_ref','conversation_id'])),
    ToolSpec('userio.messenger.safe_action',
        'Execute one source-bound reaction or typing indicator immediately, without approval or sending content. '
        'Keep request_id for durable idempotency; UNKNOWN outcomes must not be replayed. '
        'react payload: emoji (empty removes only where capabilities.operations.react.removal_supported is true); '
        'typing payload: active boolean. Requires the selected provider capability.',
        schema({'account_ref':{'type':'string'},'conversation_id':{'type':'string'},
                'source_message_id':{'type':'string'},'action':{'type':'string','enum':['react','typing']},
                'payload':{'oneOf':[schema({'emoji':{'type':'string','maxLength':16}}, ['emoji']),
                                    schema({'active':{'type':'boolean'}}, ['active'])]},
                'request_id':{'type':'string','minLength':16,'maxLength':128}},
               ['account_ref','conversation_id','source_message_id','action','payload','request_id'])),
    ToolSpec('userio.messenger.button_click',
        'Press one callback button on an exact Telegram message in an account-scoped conversation. '
        'Select its current visible row and column and supply the exact button label; UserIO resolves and '
        'rechecks the provider callback-data before submitting. Idempotent by request_id; an accepted or '
        'unknown submission must never be retried under a new request_id.',
        schema({'account_ref':{'type':'string'},'conversation_id':{'type':'string'},
                'source_message_id':{'type':'string'},'row':{'type':'integer','minimum':0,'maximum':99},
                'column':{'type':'integer','minimum':0,'maximum':99},
                'button_text':{'type':'string','minLength':1,'maxLength':256},
                'request_id':{'type':'string','minLength':16,'maxLength':128,
                              'pattern':r'^[a-zA-Z0-9:_-]+$'}},
               ['account_ref','conversation_id','source_message_id','row','column','button_text','request_id'])),
    ToolSpec('userio.messenger.propose',
        'Propose a source-bound reply/edit/media operation for explicit approval. Does not execute. Use safe_action for reactions and typing. Keep request_id for dedup.',
        schema({'account_ref':{'type':'string'},'conversation_id':{'type':'string'},'source_message_id':{'type':'string'},
                'action':{'type':'string','enum':['reply','edit','sticker','file']},
                'payload':{'type':'object'},'request_id':{'type':'string','minLength':16,'maxLength':128}},
               ['account_ref','conversation_id','source_message_id','action','payload','request_id'])),
    ToolSpec('userio.messenger.dion_admin.propose',
        'Prepare native DION group or channel creation for explicit approval. '
        'Use title and optional exact participant_ids (empty creates an isolated conversation). '
        'Then approve this exact action hash; do not repeat uncertain creation.',
        schema({'account_ref':{'type':'string','pattern':r'^dion:[A-Za-z0-9._:@-]{1,128}:[A-Za-z0-9._:@-]{1,128}$'},
                'operation':{'type':'string','enum':['group_create','channel_create']},
                'payload':schema({'title':{'type':'string','minLength':1,'maxLength':128},
                    'participant_ids':{'type':'array','maxItems':50,'uniqueItems':True,
                        'items':{'type':'string','pattern':r'^[A-Za-z0-9_-]{1,160}$'}}},['title']),
                'request_id':{'type':'string','minLength':16,'maxLength':128}},
               ['account_ref','operation','payload','request_id'])),
    ToolSpec('userio.messenger.forum_topics.list',
        'List the topics of one existing Telegram forum supergroup. Read-only, no read acknowledgement. '
        'Pages hold at most 100 topics: pass next_offset back as offset until it is null; a short page is not the end. '
        'can_create_topic says whether the account may create topics there.',
        schema({'account_ref':{'type':'string','pattern':r'^telegram:[1-9][0-9]*$'},
                'conversation_id':{'type':'string','minLength':1},
                'limit':{'type':'integer','minimum':1,'maximum':100},
                'offset':schema({key:{'type':'integer','minimum':0,'maximum':2147483647}
                                 for key in ('offset_date','offset_id','offset_topic')})},
               ['account_ref','conversation_id'])),
    ToolSpec('userio.messenger.forum_topics.create',
        'Create one topic with this exact title in an existing Telegram forum supergroup. The account must be the '
        'creator or an admin with the manage topics right, and the credential needs Telegram admin permission; '
        'otherwise the call is refused with a reason and nothing changes. Title: at most 128 UTF-8 bytes. '
        'Returns the topic_id/thread_id verified by reading the topic back. Keep request_id: on status unknown '
        'repeat the same call, never a new request_id. Editing, closing, deleting and pinning topics are not offered.',
        schema({'account_ref':{'type':'string','pattern':r'^telegram:[1-9][0-9]*$'},
                'conversation_id':{'type':'string','minLength':1},
                'title':{'type':'string','minLength':1,'maxLength':128},
                'request_id':{'type':'string','minLength':16,'maxLength':128,'pattern':r'^[a-zA-Z0-9:_-]+$'}},
               ['account_ref','conversation_id','title','request_id'])),
    ToolSpec('userio.messenger.telegram_admin.create',
        'Create a Telegram group or private broadcast channel immediately in one call, without approval. '
        'Use a stable telegram:<TelegramUserID> account_ref. Keep request_id for idempotency: '
        'accepted or uncertain creation must never be repeated under a new ID. '
        'group_create payload: title and participant_ids (exact numeric IDs, or @usernames on a supporting connector); channel_create payload: title and optional about. '
        'Inviting/removing members of existing chats and deleting channels still require explicit approval.',
        schema({'account_ref':{'type':'string','pattern':r'^telegram:[1-9][0-9]*$'},
                'operation':{'type':'string','enum':['group_create','channel_create']},
                'payload':{'oneOf':[
                    schema({'title':{'type':'string','minLength':1,'maxLength':128},
                            'participant_ids':{'type':'array','minItems':1,'maxItems':50,'uniqueItems':True,
                                'items':{'type':'string','pattern':r'^(?:[1-9][0-9]*|@[A-Za-z][A-Za-z0-9_]{4,31})$'}}}, ['title','participant_ids']),
                    schema({'title':{'type':'string','minLength':1,'maxLength':128},
                            'about':{'type':'string','maxLength':255}}, ['title'])]},
                'request_id':{'type':'string','minLength':16,'maxLength':128,'pattern':r'^[a-zA-Z0-9:_-]+$'}},
               ['account_ref','operation','payload','request_id'])),
    ToolSpec('userio.messenger.telegram_admin.propose',
        'Prepare a Telegram member invitation/removal or channel deletion for explicit approval. Never executes the Telegram change. Use telegram_admin.create for immediate group/channel creation. Channel deletion requires the exact phrase DELETE CHANNEL <peer_id>; supergroup removal is a ban.',
        schema({'account_ref':{'type':'string'},'operation':{'type':'string','enum':['group_invite','group_remove','channel_delete']},
                'payload':{'type':'object'},'request_id':{'type':'string','minLength':16,'maxLength':128}},
               ['account_ref','operation','payload','request_id'])),
    ToolSpec('userio.messenger.get',
        'Read the durable operation and receipt. For registered group creation this can reconcile readback. Sending means UNKNOWN: never replay with a new request ID.',
        schema({'action_id':{'type':'string'}}, ['action_id'])),
    ToolSpec('userio.messenger.approve',
        'Execute only this explicitly approved immutable operation. Bind approval to its exact hash; no automatic model approval.',
        schema({'action_id':{'type':'string'}, 'expected_hash':{'type':'string'}, 'confirm':{'type':'boolean'},
                'question':{'type':'object','properties':{
                    'event_seq':{'type':'integer','minimum':1},
                    'revision':{'type':'string','maxLength':128},
                    'epoch':{'type':'integer','minimum':1},
                    'lease_token':{'type':'string','minLength':1,'maxLength':256}},
                    'required':['event_seq','revision','epoch','lease_token'],
                    'additionalProperties':False}},
               ['action_id','expected_hash','confirm'])),
)
TOOL_SPECS = (*TOOL_SPECS, *MESSENGER_SPECS)

MATRIX_CALL_SPECS = (
    ToolSpec('userio.calls.matrix.start',
        'Start one explicitly authorized AI voice call in a joined two-person Matrix room. '
        'Keep request_id: accepted or unknown calls must never be replayed. Returns a durable call receipt.',
        schema({'account_ref':{'type':'string'},'room_id':{'type':'string'},'target':{'type':'string'},
                'purpose':{'type':'string','maxLength':12000},'greeting':{'type':'string','maxLength':1000},
                'request_id':{'type':'string','minLength':16,'maxLength':128},
                'max_seconds':{'type':'integer','minimum':30,'maximum':600},'confirm':{'type':'boolean'}},
               ['account_ref','room_id','target','purpose','request_id','confirm'])),
    ToolSpec('userio.calls.matrix.get','Read an owned call receipt without calling again.',
        schema({'call_id':{'type':'string'}},['call_id'])),
    ToolSpec('userio.calls.matrix.stop','End this owned Matrix call; never dial another call.',
        schema({'call_id':{'type':'string'}},['call_id'])),
)
TOOL_SPECS = (*TOOL_SPECS, *MATRIX_CALL_SPECS)

TELEGRAM_CALL_SPECS = (
    ToolSpec('userio.calls.telegram.start',
        'Start one explicitly authorized AI Secretary voice call through its existing Telegram client. '
        'Keep request_id: admitted or unknown calls must never be replayed.',
        schema({'account_ref':{'type':'string'},'target':{'type':'string'},
                'purpose':{'type':'string','maxLength':500},'greeting':{'type':'string','maxLength':1000},
                'request_id':{'type':'string','minLength':16,'maxLength':128},
                'max_seconds':{'type':'integer','minimum':30,'maximum':600},'confirm':{'type':'boolean'}},
               ['account_ref','target','purpose','request_id','confirm'])),
    ToolSpec('userio.calls.telegram.get','Read this owned Telegram call receipt without dialing again.',
        schema({'call_id':{'type':'string'}},['call_id'])),
    ToolSpec('userio.calls.telegram.stop','End this owned Telegram call; never dial another call.',
        schema({'call_id':{'type':'string'}},['call_id'])),
)
TOOL_SPECS = (*TOOL_SPECS, *TELEGRAM_CALL_SPECS)

DION_CALL_SPECS = (
    ToolSpec('userio.calls.dion.start',
        'Create or join an explicitly authorized isolated DION VP8 data tunnel. No microphone or speech audio. '
        'Omit room_id to create a new isolated room; joining requires isolated_tunnel=true. Never use ordinary shared meetings. '
        'Keep request_id: accepted or unknown calls are never replayed under another ID.',
        schema({'account_ref':{'type':'string','pattern':r'^dion:[A-Za-z0-9._:@-]{1,128}:[A-Za-z0-9._:@-]{1,128}$'},
                'room_id':{'type':'string','maxLength':2048},
                'isolated_tunnel':{'type':'boolean','default':False},
                'request_id':{'type':'string','minLength':16,'maxLength':128},
                'max_seconds':{'type':'integer','minimum':30,'maximum':3600},
                'confirm':{'type':'boolean'}},
               ['account_ref','request_id','confirm'])),
    ToolSpec('userio.calls.dion.get',
        'Read this owned DION call receipt without creating or joining another room.',
        schema({'call_id':{'type':'string'}},['call_id'])),
    ToolSpec('userio.calls.dion.stop',
        'Leave this owned DION call; never creates or joins another room.',
        schema({'call_id':{'type':'string'}},['call_id'])),
)
TOOL_SPECS = (*TOOL_SPECS, *DION_CALL_SPECS)

MESSAGE_PREPARE_SPECS = (
    ToolSpec('userio.messages.prepare',
        'Prepare one message draft for either a known conversation_id or account_ref plus a new contact identifier. '
        'Resolve new recipients to a canonical peer before storing the draft. Nothing is sent: send the exact '
        'returned draft with userio.messages.send now or userio.messages.schedule later. Retries with the same request_id reuse the same draft. '
        'Optional reply_to is a source-bound object {message_id, expected_text, thread_id?} that names the exact '
        'incoming message this draft answers; it is validated against the stored message, stored immutably, '
        'returned in the prepared draft and delivered as a real threaded reply. There is no default reply target: '
        'without reply_to the message is sent as an ordinary message.',
        dict(schema({'conversation_id':{'type':'string','minLength':1},
            'account_ref':{'type':'string','maxLength':128},
            'identifier':{'type':'string','minLength':1,'maxLength':256},
            'text':{'type':'string','maxLength':65536},
            'entities':_ENTITIES,
            'media':{'type':'array','minItems':1,'maxItems':10,'description':'Telegram: ordered photos, MP4 videos or documents. Use text as caption (empty allowed).',
                'items':schema({key:{'type':'string'} for key in ('filename','mime_type','data_base64','sha256')},['filename','mime_type','data_base64','sha256'])},
            'reply_to':{'type':'object','additionalProperties':False,
                'description':'Source-bound reply anchor. It names the exact incoming message this draft answers.',
                'properties':{
                    'message_id':{'type':'string','minLength':1,'maxLength':32,
                        'description':'Provider message id of the incoming message.'},
                    'expected_text':{'type':'string','minLength':1,'maxLength':65536,
                        'description':'Exact text of that incoming message.'},
                    'thread_id':{'type':'string','maxLength':32,
                        'description':'Optional provider topic id of that incoming message.'}},
                'required':['message_id','expected_text']},
            'request_id':{'type':'string','minLength':16,'maxLength':80}}, ['text','request_id']),
            oneOf=[{'required':['conversation_id'],'not':{'required':['identifier']}},
                   {'required':['account_ref','identifier'],'not':{'required':['conversation_id']}}])),
)

MESSAGE_SEND_SPECS = (
    ToolSpec('userio.messages.send',
        'Send one exact approved draft. The reviewed snapshot is mandatory: expected_text, expected_chat_id and '
        'expected_attachments must match the prepared draft exactly. Nothing is sent without confirm=true. '
        'The send is durable and idempotent: a repeated call returns the stored receipt instead of sending twice. '
        'Immediate delivery only. For future Telegram posts use userio.messages.schedule instead.',
        schema({'draft_id':{'type':'string'},'confirm':{'type':'boolean'},
            'expected_text':{'type':'string'},
            'expected_chat_id':{'type':'string','description':'Exact stored draft conversation_id.'},
            'expected_attachments':{'type':'array','items':{'type':'string'},
                'description':'Must be empty for text-only drafts.'}},
               ['draft_id','confirm','expected_text','expected_chat_id','expected_attachments'])),
)
_send = MESSAGE_SEND_SPECS[0].input_schema
_date = {'type':'integer','description':'Unix seconds UTC, at least 60 seconds ahead and less than 366 days away.'}
_chat = {'conversation_id':{'type':'string'}}
_change = {**_chat,'message_id':{'type':'integer'},'expected_version':{'type':'string'},'confirm':{'type':'boolean'}}
MESSAGE_SEND_SPECS += (
    ToolSpec('userio.messages.schedule','Schedule one reviewed Telegram draft natively. Prepare first; editable in Telegram. One draft per date.',
             schema({**_send['properties'],'schedule_date':_date},[*_send['required'],'schedule_date'])),
    ToolSpec('userio.messages.scheduled_list','Read the live Telegram scheduled queue, including item IDs, album groups and versions.',schema(_chat,list(_chat))),
    ToolSpec('userio.messages.scheduled_edit','Edit the text or caption of a scheduled Telegram item, or move a standalone post. Copy expected_version from scheduled_list.',
             schema({**_change,'text':{'type':'string'},'schedule_date':_date},list(_change))),
    ToolSpec('userio.messages.scheduled_cancel','Cancel one scheduled Telegram item by ID and version from scheduled_list. For an album cancel each item.',schema(_change,list(_change))),
)
TOOL_SPECS = (*TOOL_SPECS, *MESSAGE_PREPARE_SPECS, *MESSAGE_SEND_SPECS)

TELEMOST_SPECS = (
    ToolSpec('userio.meetings.telemost.start',
        'Join one explicitly requested Telemost meeting as a visible, muted recorder in one call; no separate approval. Never replay accepted or UNKNOWN joins.',
        schema({'url':{'type':'string','maxLength':2048},'request_id':{'type':'string','minLength':16,'maxLength':128},
                'max_seconds':{'type':'integer','minimum':30,'maximum':7200},
                'confirm':{'type':'boolean','description':'Deprecated and ignored; the call itself authorizes the join.'}},
               ['url','request_id'])),
    ToolSpec('userio.meetings.telemost.get','Read recording, audio links and transcription for this owned meeting.',
        schema({'meeting_id':{'type':'string'}},['meeting_id'])),
    ToolSpec('userio.meetings.telemost.stop','Stop this owned recording without joining another meeting.',
        schema({'meeting_id':{'type':'string'}},['meeting_id'])),
)
TOOL_SPECS = (*TOOL_SPECS, *TELEMOST_SPECS)

MATRIX_MEETING_SPECS = (
    ToolSpec('userio.meetings.matrix.start',
        'Join one explicitly requested MatrixRTC room as a visible, muted recorder; no camera or microphone. Never replay accepted or UNKNOWN joins.',
        schema({'account_ref':{'type':'string','pattern':'^matrix:'},
                'room_id':{'type':'string','minLength':2,'maxLength':512},
                'request_id':{'type':'string','minLength':16,'maxLength':128},
                'max_seconds':{'type':'integer','minimum':30,'maximum':7200}},
               ['account_ref','room_id','request_id'])),
    ToolSpec('userio.meetings.matrix.get',
        'Read capture status, track metadata and the transcript conversation for this owned MatrixRTC meeting.',
        schema({'meeting_id':{'type':'string'}},['meeting_id'])),
    ToolSpec('userio.meetings.matrix.stop',
        'Stop this owned MatrixRTC recording without joining another room.',
        schema({'meeting_id':{'type':'string'}},['meeting_id'])),
)
TOOL_SPECS = (*TOOL_SPECS, *MATRIX_MEETING_SPECS)

DIAGNOSTIC_SPECS = (
    ToolSpec('userio.diagnostic.create',
        'Create an owned virtual test chat in UserIO. actor_ref is a test label, not identity or permission. No external provider.',
        schema({'request_id':{'type':'string','minLength':16,'maxLength':128},
                'title':{'type':'string','maxLength':160},'actor_ref':{'type':'string','maxLength':160}}, ['request_id'])),
    ToolSpec('userio.diagnostic.get', 'Read this owned UserIO diagnostic conversation and its actual persisted test messages.',
        schema({'conversation_id':{'type':'string'}}, ['conversation_id'])),
    ToolSpec('userio.diagnostic.message', 'Write ONE virtual test input or answer in an owned diagnostic chat. Durable request dedup; never invokes any real messaging provider.',
        schema({'conversation_id':{'type':'string'},'request_id':{'type':'string','minLength':16,'maxLength':128},
                'body':{'type':'string','maxLength':16384},'direction':{'type':'string','enum':['incoming','outgoing']}},
               ['conversation_id','request_id','body'])),
)
TOOL_SPECS = (*TOOL_SPECS, *DIAGNOSTIC_SPECS)

TOOL_CAPABILITIES = {
    "search": "read", "fetch": "read",
    "userio.messages.prepare": "send",
    'userio.diagnostic.create':'send','userio.diagnostic.get':'read','userio.diagnostic.message':'send',
    'userio.meetings.telemost.start':'send','userio.meetings.telemost.get':'read','userio.meetings.telemost.stop':'send',
    'userio.meetings.matrix.start':'send','userio.meetings.matrix.get':'read','userio.meetings.matrix.stop':'send',
    'userio.calls.telegram.start':'send', 'userio.calls.telegram.get':'read', 'userio.calls.telegram.stop':'send',
    'userio.calls.matrix.start':'send', 'userio.calls.matrix.get':'read', 'userio.calls.matrix.stop':'send',
    'userio.messenger.upload': 'send',
    'userio.messenger.upload_status': 'send',
    'userio.messenger.account_read': 'read',
    'userio.messenger.account_write': 'send',
    'userio.messenger.events': 'read',
    'userio.messenger.capabilities': 'read',
    'userio.messenger.history': 'read',
    'userio.messenger.has_contacted': 'read',
    'userio.messenger.resolve': 'read',
    'userio.messenger.media': 'download',
    'userio.messenger.get': 'read',
    'userio.messenger.safe_action': 'send',
    'userio.messenger.propose': 'send',
    'userio.messenger.dion_admin.propose': 'send',
    'userio.messenger.forum_topics.list': 'read',
    'userio.messenger.forum_topics.create': 'send',
    'userio.messenger.telegram_admin.create': 'send',
    'userio.messenger.telegram_admin.propose': 'send',
    'userio.messenger.approve': 'send',
    "userio.channels.list": "read",
    "userio.channels.search": "read",
    "userio.channels.export": "read",
    "userio.contacts.resolve": "read",
    "userio.channels.read": "read",
    "userio.channels.download": "download",
    "userio.workspace.poll": "read",
    "userio.workspace.claim": "read",
    "userio.workspace.renew": "read",
    "userio.workspace.complete": "read",
    "userio.workspace.fail": "read",
    "userio.workspace.claim_log": "read",
    "userio.workspace.exclusions.list": "read",
    "userio.workspace.exclusions.add": "send",
    "userio.workspace.exclusions.remove": "send",
    "userio.workspace.policy.get": "read",
    "userio.workspace.policy.set_default": "send",
    "userio.workspace.policy.telegram_bots.set": "send",
    "userio.workspace.policy.chats.list": "read",
    "userio.workspace.policy.chats.set": "send",
    "userio.workspace.policy.evaluate": "read",
    "userio.workspace.triage.get": "read",
    "userio.workspace.triage.set": "send",
    "userio.workspace.triage.feedback": "send",
    "userio.inbox.list_new": "read",
    "userio.conversation.get": "read",
    "userio.message.mark_seen": "read",
    "userio.draft.update": "send",
    "userio.draft.status": "send",
    "userio.draft.delete": "send",
    "userio.messages.send": "send",
    **{spec.name:'send' for spec in MESSAGE_SEND_SPECS[1:]},
    "userio.draft.reconcile_delivery": "send",
    "userio.conversation.delete_local": "read",
    "userio.accounts.list": "read",
    "userio.accounts.add": "read",
    "userio.ai.propose": "send",
}


# Addressed question coordination reuses native UserIO account and send grants.
_QUESTION_FIELDS = {
    "event_seq": {"type": "integer", "minimum": 1},
    "revision": {"type": "string", "maxLength": 128},
    "request_id": {"type": "string", "minLength": 1, "maxLength": 256},
    "lease_token": {"type": "string", "minLength": 1, "maxLength": 256},
    "epoch": {"type": "integer", "minimum": 1},
    "ttl": {"type": "integer", "minimum": 30, "maximum": 900},
    "pending_question": {"type": "string", "maxLength": 256},
    "card_id": {"type": "string", "maxLength": 256},
    "target_holder": {"type": "string", "enum": ["dot", "manager"]},
    "result_ref": {"type": "string", "maxLength": 256},
}
QUESTION_REQUIRED = {
    "acquire": ("event_seq", "revision", "request_id"),
    "renew": ("event_seq", "revision", "lease_token", "epoch", "request_id"),
    "pause": ("event_seq", "revision", "request_id"),
    "handoff": ("event_seq", "revision", "request_id", "target_holder"),
    "resume": ("event_seq", "revision", "request_id"),
    "result_saved": ("event_seq", "revision", "lease_token", "epoch",
                     "request_id", "result_ref"),
    "reconcile": ("event_seq", "revision", "request_id"),
    "complete": ("event_seq", "revision", "lease_token", "epoch", "request_id"),
    "audit": ("event_seq",),
}
QUESTION_OPTIONAL = {
    "acquire": ("ttl", "pending_question", "card_id"),
    "renew": ("ttl",), "resume": ("ttl",),
}
QUESTION_TOOL_SPECS = tuple(
    ToolSpec("userio.messenger.question." + operation,
             "Authenticated question lease and original UserIO outgoing "
             "receipt operation; does not grant send authority.",
             schema({k: _QUESTION_FIELDS[k]
                     for k in required + QUESTION_OPTIONAL.get(operation, ())},
                    list(required)))
    for operation, required in QUESTION_REQUIRED.items()
)
TOOL_SPECS = (*TOOL_SPECS, *QUESTION_TOOL_SPECS)
TOOL_CAPABILITIES.update({spec.name: "send" for spec in QUESTION_TOOL_SPECS})
