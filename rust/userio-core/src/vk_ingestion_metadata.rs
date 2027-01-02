//! Exact ordinary VK personal/community worker metadata projection.
//! Caller already owns adapter mode, decoded provider row and trusted peer
//! binding. No body, attachment, account identity, cursor, permission,
//! eligibility, record write, provider access or admission is supplied here.

/// Preserve Python's exact int-vs-bool-vs-float distinction for decoded
/// metadata. Other covers nonnumeric/missing values, never coerces text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Scalar {
    Int(i128),
    Float(f64),
    Bool(bool),
    Other,
}

impl Scalar {
    fn exact_int(self) -> Option<i128> {
        match self {
            Self::Int(value) => Some(value),
            _ => None,
        }
    }

    // Python numeric equality to a fixed integer; bool and float compare
    // numerically, but exact-int checks above must still exclude them.
    // Targets are only 1 and negated i64 group id, so f64 -> i128
    // saturation cannot falsely equal either target.
    fn equals_integer(self, target: i128) -> bool {
        match self {
            Self::Int(value) => value == target,
            Self::Bool(value) => (if value { 1 } else { 0 }) == target,
            Self::Float(value) => {
                value.is_finite() && value.fract() == 0.0 && value as i128 == target
            }
            Self::Other => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VkMode {
    Personal,
    Community { group_id: i64 },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RowMetadata {
    pub id: Scalar,
    pub date: Scalar,
    pub out: Scalar,
    pub author: Scalar,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Direction {
    Incoming,
    Outgoing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PeerKind {
    Direct,
    Group,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReadMetadata {
    pub direction: Direction,
    pub provider_read: Option<bool>,
    pub kind: PeerKind,
}

/// Only the numeric metadata part of legacy vk_*_message. None is the
/// existing invalid-id/date refusal. A Some result does NOT mean eligible
/// ingestion: ordinary body presence and all trusted caller checks remain.
pub(crate) fn project(
    mode: VkMode,
    peer_id: i64,
    peer_type: &str,
    row: RowMetadata,
    in_read: Scalar,
) -> Option<ReadMetadata> {
    let id = row.id.exact_int().filter(|id| *id > 0)?;
    row.date.exact_int().filter(|date| *date > 0)?;
    let outgoing = row.out.equals_integer(1)
        || match mode {
            VkMode::Community { group_id } => row.author.equals_integer(-i128::from(group_id)),
            VkMode::Personal => false,
        };
    let provider_read = if outgoing {
        None
    } else {
        in_read.exact_int().map(|watermark| id <= watermark)
    };
    // These are intentionally NOT the same personal/community policy.
    let kind = match mode {
        VkMode::Community { .. } => {
            if peer_type == "chat" || peer_id >= 2_000_000_000 {
                PeerKind::Group
            } else if peer_type == "user" {
                PeerKind::Direct
            } else {
                PeerKind::Unknown
            }
        }
        VkMode::Personal => {
            if peer_type == "chat" {
                PeerKind::Group
            } else if matches!(peer_type, "user" | "group") {
                PeerKind::Direct
            } else if peer_id >= 2_000_000_000 {
                PeerKind::Group
            } else {
                PeerKind::Direct
            }
        }
    };
    Some(ReadMetadata {
        direction: if outgoing {
            Direction::Outgoing
        } else {
            Direction::Incoming
        },
        provider_read,
        kind,
    })
}

/// The exact sender lexeme subset needed by legacy sender display. Other
/// decimal-coercible types, such as a float, bool or compound JSON value,
/// are not exact integers or an exact peer string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SenderLexeme<'a> {
    Int(i128),
    Text(&'a str),
    Other,
}

#[derive(Debug, PartialEq)]
pub(crate) struct EnvelopeMetadata<'a> {
    pub sender: String,
    pub sender_name: &'a str,
    pub received_at: f64,
    pub edited_at: f64,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) struct UnverifiedTimestamp;

/// Adjacent ordinary timestamp/sender display fields of vk_*_message.
/// Exact int id/date must be positive as in project(); body presence and
/// a trusted caller's binding/eligibility remain separate. Sender label is
/// metadata only, never provider identity or authorization.
pub(crate) fn project_envelope<'a>(
    mode: VkMode,
    peer_id: i64,
    id: Scalar,
    date: Scalar,
    update_time: Scalar,
    sender: SenderLexeme<'_>,
    title: &'a str,
) -> Result<Option<EnvelopeMetadata<'a>>, UnverifiedTimestamp> {
    if !id.exact_int().is_some_and(|id| id > 0) {
        return Ok(None);
    }
    let Some(date) = date.exact_int().filter(|date| *date > 0) else {
        return Ok(None);
    };
    let edited_at = match update_time {
        Scalar::Int(value) => value as f64,
        Scalar::Float(value) => value,
        _ => 0.0, // exact Python type(int,float) excludes bool and text
    };
    // Unsupported non-finite provider values are not ordinary verified
    // envelope timestamps. Never pass them into a future stored row.
    if !edited_at.is_finite() {
        return Err(UnverifiedTimestamp);
    }
    let peer = peer_id.to_string();
    let (sender, matches_peer) = match sender {
        SenderLexeme::Int(value) => {
            let value = value.to_string();
            let matches = value == peer;
            (value, matches)
        }
        // Personal sender_name uses str(from_id)==peer independently of
        // sender's exact-int check. A textual exact match still gives the
        // caller title even though sender itself falls back to peer.
        SenderLexeme::Text(value) => {
            let matches = value == peer.as_str();
            (peer, matches)
        }
        SenderLexeme::Other => (peer, false),
    };
    Ok(Some(EnvelopeMetadata {
        sender,
        sender_name: if mode == VkMode::Personal && matches_peer {
            title
        } else {
            ""
        },
        received_at: date as f64,
        edited_at,
    }))
}

#[cfg(test)]
#[path = "vk_ingestion_metadata_tests.rs"]
mod tests;
