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

#[cfg(test)]
#[path = "vk_ingestion_metadata_tests.rs"]
mod tests;
