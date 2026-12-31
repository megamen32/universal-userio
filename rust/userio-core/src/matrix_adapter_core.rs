//! Pure Matrix text history projection and bounded gap-page contract.
//! The caller admits rooms, decodes transport data, compares the trusted
//! sender identity, and performs every I/O effect. No provider connection,
//! account lookup, capability, message send, store update or cursor write.
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Timestamp {
    Missing,
    Milliseconds(f64),
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MessageBody<'a> {
    Text(Option<&'a str>),
    Replacement {
        original: Option<&'a str>,
        body: Option<&'a str>,
    },
    Other,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum EventKind<'a> {
    Other,
    RoomMessage(MessageBody<'a>),
}

/// Decoded ordinary provider event. Unsupported JSON types stay with the
/// existing decoder; this DTO never establishes room or account membership.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Event<'a> {
    pub(crate) event_id: Option<&'a str>,
    pub(crate) sender: Option<&'a str>,
    pub(crate) timestamp: Timestamp,
    pub(crate) kind: EventKind<'a>,
}

pub(crate) struct RoomTimeline<'a> {
    pub(crate) room_id: &'a str,
    pub(crate) events: &'a [Event<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Incoming,
    Outgoing,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Message<'a> {
    pub(crate) room_id: &'a str,
    pub(crate) event_id: &'a str,
    pub(crate) sender: &'a str,
    pub(crate) body: &'a str,
    pub(crate) received_at: f64,
    pub(crate) direction: Direction,
}

#[derive(Debug, PartialEq)]
pub(crate) struct PollProjection<'a> {
    pub(crate) messages: Vec<Message<'a>>,
    pub(crate) next_batch: &'a str,
    pub(crate) consumed: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProjectionError {
    BatchLimit,
    InvalidTimestamp,
    InvalidContent,
}

/// Mirrors the reader's ordering after the caller has selected room timelines.
/// Duplicate event IDs are per-room and consumed before kind/direction
/// filtering. The batch limit counts valid projections before dropping
/// missing sender/event IDs, exactly like the Python reader. On failure no
/// new cursor or partial projection is returned.
pub(crate) fn project_poll<'a>(
    next_batch: &'a str,
    initial: bool,
    rooms: &[RoomTimeline<'a>],
    own_sender: &str,
    include_own: bool,
    limit: usize,
) -> Result<PollProjection<'a>, ProjectionError> {
    let mut messages = Vec::new();
    if initial {
        return Ok(PollProjection {
            messages,
            next_batch,
            consumed: 0,
        });
    }
    let mut count = 0;
    for room in rooms {
        let mut seen = HashSet::new();
        for event in room.events {
            let event_id = event.event_id.unwrap_or("");
            if !event_id.is_empty() && !seen.insert(event_id) {
                continue;
            }
            let EventKind::RoomMessage(content) = event.kind else {
                continue;
            };
            let own = event.sender == Some(own_sender);
            if own && !include_own {
                continue;
            }
            let received_at = match event.timestamp {
                Timestamp::Missing => 0.0,
                Timestamp::Milliseconds(ms) if ms.is_finite() => ms / 1000.0,
                _ => return Err(ProjectionError::InvalidTimestamp),
            };
            // Matrix replacement events update the original projected ID.
            // Unlike normal text, empty replacement bodies are ignored.
            let (id, body) = match content {
                MessageBody::Text(Some(body)) => (event_id, body),
                MessageBody::Replacement {
                    original: Some(original),
                    body: Some(body),
                } if !original.is_empty() && !body.is_empty() => (original, body),
                MessageBody::Invalid => return Err(ProjectionError::InvalidContent),
                _ => continue,
            };
            if count >= limit {
                return Err(ProjectionError::BatchLimit);
            }
            count += 1;
            let sender = event.sender.unwrap_or("");
            if id.is_empty() || sender.is_empty() {
                continue;
            }
            messages.push(Message {
                room_id: room.room_id,
                event_id: id,
                sender,
                body,
                received_at,
                direction: if own {
                    Direction::Outgoing
                } else {
                    Direction::Incoming
                },
            });
        }
    }
    Ok(PollProjection {
        messages,
        next_batch,
        consumed: count,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GapRequest<'a> {
    pub(crate) from: &'a str,
    pub(crate) to: &'a str,
    pub(crate) limit: usize,
    pub(crate) direction: &'static str,
    pub(crate) filter_event_type: &'static str,
}

/// A decoded response: invalid JSON/chunk/end types remain decoder errors,
/// before this data enters the pure transition.
pub(crate) struct GapPage<'a, T> {
    pub(crate) chunk: Vec<T>,
    pub(crate) end: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GapError {
    MissingStart,
    CatchUpBudget,
    HistoryBatchLimit,
    UnexpectedPage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GapEnd {
    MissingOrEmpty,
    ExactStop,
    Next,
}

/// One already received page's pure continuation decision. Counts include
/// raw omitted slots; the caller retains cursor bytes, room/account scope,
/// current call budget and all provider/storage effects.
fn gap_page_complete(
    raw_limit: usize,
    received_count: usize,
    chunk_count: usize,
    end: GapEnd,
) -> Result<bool, GapError> {
    if received_count
        .checked_add(chunk_count)
        .is_none_or(|total| total > raw_limit)
    {
        return Err(GapError::HistoryBatchLimit);
    }
    Ok(end != GapEnd::Next)
}

pub(crate) fn evaluate_gap_page(
    input: &serde_json::Value,
) -> Result<serde_json::Value, &'static str> {
    if !crate::command::keys(
        input,
        &["limit", "received_count", "chunk_count", "end_kind"],
    ) {
        return Err("invalid_input");
    }
    let count = |key: &str| {
        input[key]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("invalid_input")
    };
    let end = match input["end_kind"].as_str() {
        Some("missing") => GapEnd::MissingOrEmpty,
        Some("stop") => GapEnd::ExactStop,
        Some("next") => GapEnd::Next,
        _ => return Err("invalid_input"),
    };
    match gap_page_complete(
        count("limit")?,
        count("received_count")?,
        count("chunk_count")?,
        end,
    ) {
        Ok(complete) => Ok(serde_json::json!({"complete": complete})),
        Err(GapError::HistoryBatchLimit) => Ok(serde_json::json!({"error": "history_batch_limit"})),
        Err(_) => Err("invalid_input"),
    }
}

pub(crate) struct Gap<T> {
    next: Option<String>,
    stop: String,
    raw_limit: usize,
    seen: HashSet<String>,
    events: Vec<T>,
    awaiting: bool,
    failed: bool,
}

impl<T> Gap<T> {
    pub(crate) fn begin(
        start: Option<&str>,
        stop: &str,
        raw_limit: usize,
    ) -> Result<Self, GapError> {
        let start = start
            .filter(|cursor| !cursor.is_empty())
            .ok_or(GapError::MissingStart)?;
        Ok(Self {
            next: Some(start.to_owned()),
            stop: stop.to_owned(),
            raw_limit,
            seen: HashSet::new(),
            events: Vec::new(),
            awaiting: false,
            failed: false,
        })
    }

    /// The caller supplies the shared per-poll call count and clock outcome;
    /// this functional core does not read clocks or dispatch requests.
    pub(crate) fn request(
        &mut self,
        shared_calls: &mut usize,
        before_deadline: bool,
    ) -> Result<Option<GapRequest<'_>>, GapError> {
        if self.failed || self.awaiting {
            self.failed = true;
            return Err(GapError::UnexpectedPage);
        }
        let Some(from) = self.next.as_deref() else {
            return Ok(None);
        };
        if *shared_calls >= 64 || !before_deadline || !self.seen.insert(from.to_owned()) {
            self.failed = true;
            return Err(GapError::CatchUpBudget);
        }
        *shared_calls += 1;
        self.awaiting = true;
        Ok(Some(GapRequest {
            from,
            to: &self.stop,
            limit: self.raw_limit.clamp(1, 100),
            direction: "b",
            filter_event_type: "m.room.message",
        }))
    }

    pub(crate) fn accept(&mut self, page: GapPage<'_, T>) -> Result<(), GapError> {
        if self.failed || !self.awaiting {
            self.failed = true;
            return Err(GapError::UnexpectedPage);
        }
        let end = match page.end {
            None | Some("") => GapEnd::MissingOrEmpty,
            Some(end) if end == self.stop.as_str() => GapEnd::ExactStop,
            Some(_) => GapEnd::Next,
        };
        let complete =
            match gap_page_complete(self.raw_limit, self.events.len(), page.chunk.len(), end) {
                Ok(complete) => complete,
                Err(error) => {
                    self.failed = true;
                    return Err(error);
                }
            };
        self.events.extend(page.chunk);
        self.awaiting = false;
        // A filtered empty chunk can still have another page. Stop only at
        // the exact prior sync bound or a missing/empty provider end.
        self.next = if complete {
            None
        } else {
            page.end.map(str::to_owned)
        };
        Ok(())
    }

    pub(crate) fn is_complete(&self) -> bool {
        !self.failed && !self.awaiting && self.next.is_none()
    }

    /// Provider pages use backward order; only a terminal state can expose
    /// the reversed complete sequence, never a partial rejected gap.
    pub(crate) fn finish(mut self) -> Result<Vec<T>, GapError> {
        if self.failed || self.awaiting || self.next.is_some() {
            return Err(GapError::UnexpectedPage);
        }
        self.events.reverse();
        Ok(self.events)
    }
}
