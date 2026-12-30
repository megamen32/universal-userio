//! Pure Yandex Messenger history projection and decoded paging contract.
//! The existing caller owns provider/web access, decoding, account/room
//! admission, storage, reconciliation effects and transport. No credentials,
//! network, sends or authorization are implemented here.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Text<'a> {
    Absent,
    Direct(&'a str),
    Nested(Option<&'a str>),
}

/// Opaque already-serialized FileInfo from the existing provider decoder.
/// Presence and reference bytes are distinct from an absent attachment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Attachments<'a> {
    pub(crate) image: Option<&'a str>,
    pub(crate) misc_file: Option<&'a str>,
    pub(crate) voice: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NativeMessage<'a> {
    pub(crate) timestamp: Option<i64>,
    pub(crate) last_edit_timestamp: Option<f64>,
    pub(crate) author_guid: Option<&'a str>,
    pub(crate) author_display: Option<&'a str>,
    pub(crate) author_is_robot: bool,
    pub(crate) text: Text<'a>,
    pub(crate) attachments: Attachments<'a>,
}

pub(crate) struct Chat<'a> {
    pub(crate) peer: &'a str,
    pub(crate) partner_present: bool,
    pub(crate) partner_display: Option<&'a str>,
    pub(crate) chat_name: Option<&'a str>,
    pub(crate) messages: &'a [NativeMessage<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConversationKind { Direct, Channel, Group }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction { Incoming, Outgoing }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttachmentKind { Image, File, Voice }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Attachment<'a> {
    pub(crate) kind: AttachmentKind,
    pub(crate) provider_ref: &'a str,
    pub(crate) idx: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InboxProjection<'a> {
    pub(crate) source: &'static str,
    pub(crate) message_id: String,
    pub(crate) sender: &'a str,
    pub(crate) sender_name: String,
    pub(crate) body: &'a str,
    pub(crate) attachments: Vec<Attachment<'a>>,
    pub(crate) received_at: f64,
    pub(crate) edited_at: f64,
    pub(crate) direction: Direction,
    pub(crate) peer_id: &'a str,
    pub(crate) conversation_title: String,
    pub(crate) conversation_kind: ConversationKind,
    pub(crate) sender_is_bot: bool,
    pub(crate) reconciliation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProjectionError { InvalidEditTimestamp }

fn private_peer_shape(peer: &str) -> bool {
    let bytes = peer.as_bytes();
    if bytes.len() != 73 || bytes[36] != b'_' {
        return false;
    }
    let valid = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-';
    bytes[..36].iter().all(valid) && bytes[37..].iter().all(valid)
}

fn shortened(value: &str) -> String {
    value.chars().take(200).collect()
}

/// Project already decoded ordinary provider values. In particular, the
/// decoder retains the exact serialized FileInfo bytes and normalizes any
/// provider-specific scalar coercions before supplying this DTO.
pub(crate) fn project<'a>(
    chat: &Chat<'a>, account_ref: &str, own_guid: &str, reconciliation: bool,
) -> Result<Vec<InboxProjection<'a>>, ProjectionError> {
    let private = chat.partner_present || private_peer_shape(chat.peer);
    let kind = if private {
        ConversationKind::Direct
    } else if chat.peer.starts_with("1/") {
        ConversationKind::Channel
    } else {
        ConversationKind::Group
    };
    let title = shortened((if private { chat.partner_display } else { chat.chat_name }).unwrap_or(""));
    let mut result = Vec::new();
    for native in chat.messages {
        let Some(guid) = native.author_guid.filter(|guid| !guid.is_empty()) else {
            continue;
        };
        let Some(stamp) = native.timestamp.filter(|stamp| *stamp > 0) else {
            continue;
        };
        let body = match native.text {
            Text::Absent => "",
            Text::Direct(body) => body,
            Text::Nested(body) => body.unwrap_or(""),
        };
        let mut attachments = Vec::new();
        for (reference, kind) in [
            (native.attachments.image, AttachmentKind::Image),
            (native.attachments.misc_file, AttachmentKind::File),
            (native.attachments.voice, AttachmentKind::Voice),
        ] {
            if let Some(provider_ref) = reference {
                attachments.push(Attachment { kind, provider_ref, idx: attachments.len() });
            }
        }
        // System/control frames with neither text nor attachment are not
        // projected as a correspondent's message.
        if body.is_empty() && attachments.is_empty() {
            continue;
        }
        let edited = native.last_edit_timestamp.unwrap_or(0.0);
        if !edited.is_finite() {
            return Err(ProjectionError::InvalidEditTimestamp);
        }
        result.push(InboxProjection {
            source: "yandex",
            message_id: format!("{account_ref}|{}:{stamp}", chat.peer),
            sender: guid,
            sender_name: shortened(native.author_display.filter(|name| !name.is_empty()).unwrap_or(guid)),
            body, attachments,
            received_at: stamp as f64 / 1_000_000.0,
            edited_at: edited / 1_000_000.0,
            direction: if guid == own_guid { Direction::Outgoing } else { Direction::Incoming },
            peer_id: chat.peer, conversation_title: title.clone(), conversation_kind: kind,
            sender_is_bot: native.author_is_robot, reconciliation,
        });
    }
    Ok(result)
}

/// Ordinary history request parameters; wire casing and actual serialization
/// remain in the provider boundary. ChatDataFilter is always the empty object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HistoryRequest<'a> {
    pub(crate) chat_id: Option<&'a str>,
    pub(crate) max_timestamp: Option<i64>,
    pub(crate) limit: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HistoryError { InvalidBounds, InvalidPeer, DifferentChat }

pub(crate) fn history_request(chat_id: &str, before: i64, limit: u8)
    -> Result<HistoryRequest<'_>, HistoryError> {
    if !(1..=50).contains(&limit) || before < 0 {
        return Err(HistoryError::InvalidBounds);
    }
    if chat_id.chars().count() > 200 {
        return Err(HistoryError::InvalidPeer);
    }
    Ok(HistoryRequest {
        chat_id: (!chat_id.is_empty()).then_some(chat_id),
        max_timestamp: (before != 0).then_some(before),
        limit,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cursor { Uninitialized, Before(i64), Done }

/// The existing backfill cursor is based on raw timestamps, not only
/// projected text/media. A control frame may still be a paging witness.
pub(crate) fn initial_cursor(messages: &[NativeMessage<'_>]) -> Cursor {
    messages.iter().filter_map(|m| m.timestamp).filter(|stamp| *stamp > 0)
        .min().map(Cursor::Before).unwrap_or(Cursor::Done)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PendingChat<'a> {
    pub(crate) peer: &'a str,
    pub(crate) cursor: Cursor,
}

/// Plan at most one historical page, in the existing pending-chat order.
/// No preference read/write, import or transport happens here.
pub(crate) fn choose_backfill<'a>(chats: &[PendingChat<'a>], turn: u64)
    -> Result<Option<HistoryRequest<'a>>, HistoryError> {
    let pending = || chats.iter().filter_map(|chat| match chat.cursor {
        Cursor::Before(before) => Some((chat.peer, before)),
        _ => None,
    });
    let count = pending().count();
    if count == 0 {
        return Ok(None);
    }
    let (peer, before) = pending().nth((turn % count as u64) as usize).expect("pending index");
    history_request(peer, before, 50).map(Some)
}

/// Observe correlation against the requested peer and compute the existing
/// next cursor from qualifying raw timestamps. This is pagination evidence
/// only; it does not admit a room, authorize any read or commit a cursor.
pub(crate) fn observe_backfill(request: HistoryRequest<'_>, returned: &[Chat<'_>])
    -> Result<Cursor, HistoryError> {
    let peer = request.chat_id.filter(|peer| !peer.is_empty()).ok_or(HistoryError::InvalidPeer)?;
    let before = request.max_timestamp.filter(|stamp| *stamp > 0).ok_or(HistoryError::InvalidBounds)?;
    if request.limit != 50 {
        return Err(HistoryError::InvalidBounds);
    }
    let mut count = 0usize;
    let mut minimum = None;
    for chat in returned {
        if chat.peer != peer {
            return Err(HistoryError::DifferentChat);
        }
        for stamp in chat.messages.iter().filter_map(|message| message.timestamp)
            .filter(|stamp| *stamp > 0 && *stamp < before) {
            count += 1;
            minimum = Some(minimum.map_or(stamp, |min: i64| min.min(stamp)));
        }
    }
    Ok(if count >= 50 {
        minimum.map(Cursor::Before).unwrap_or(Cursor::Done)
    } else {
        Cursor::Done
    })
}
