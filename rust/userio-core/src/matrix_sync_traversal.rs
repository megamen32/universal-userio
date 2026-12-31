//! Ordered outer MatrixReader.poll traversal, prior to per-room gap/projection.
//! Inputs are already trusted configured membership and sync metadata facts.
//! No cursor bytes, event data, room identity, transport, permission or
//! cursor commit. A selected slot is a local plan, never admission.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CursorPresence {
    Missing,
    Empty,
    Nonempty,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Membership {
    Listed,
    Unlisted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RoomShape {
    NonObject,
    InvalidTimeline,
    Timeline { limited_exact_true: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RoomSlot {
    pub membership: Membership,
    pub shape: RoomShape,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RoomStep {
    pub slot: usize,
    pub gap_needed: bool,
    pub remaining_limit: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TraversalError {
    InvalidSync,
    InvalidTimeline,
    UnfinishedRoom,
    WrongRoom,
    BatchLimit,
    Failed,
}

pub(crate) struct SyncTraversal<'a> {
    rooms: &'a [RoomSlot],
    wildcard: bool,
    cursor: CursorPresence,
    remaining: usize,
    position: usize,
    pending: Option<RoomStep>,
    failed: bool,
}

impl<'a> SyncTraversal<'a> {
    /// Legacy validates next_batch is a string (empty is still a string)
    /// and rooms.join is an object before the cursor=None snapshot return.
    pub(crate) fn begin(
        next_batch_is_string: bool,
        joined: Option<&'a [RoomSlot]>,
        cursor: CursorPresence,
        wildcard: bool,
        limit: usize,
    ) -> Result<Self, TraversalError> {
        let rooms = joined
            .filter(|_| next_batch_is_string)
            .ok_or(TraversalError::InvalidSync)?;
        Ok(Self {
            rooms: if cursor == CursorPresence::Missing {
                &[]
            } else {
                rooms
            },
            wildcard,
            cursor,
            remaining: limit,
            position: 0,
            pending: None,
            failed: false,
        })
    }

    fn fail<T>(&mut self, error: TraversalError) -> Result<T, TraversalError> {
        self.failed = true;
        Err(error)
    }

    /// The caller processes a selected room before advancing: the existing
    /// gap/projection receives the same remaining limit, and any error aborts.
    pub(crate) fn next_room(&mut self) -> Result<Option<RoomStep>, TraversalError> {
        if self.failed {
            return Err(TraversalError::Failed);
        }
        if self.pending.is_some() {
            return self.fail(TraversalError::UnfinishedRoom);
        }
        while let Some(room) = self.rooms.get(self.position).copied() {
            let slot = self.position;
            self.position += 1;
            if !self.wildcard && room.membership == Membership::Unlisted {
                continue;
            }
            let limited_exact_true = match room.shape {
                RoomShape::NonObject => continue,
                RoomShape::InvalidTimeline => return self.fail(TraversalError::InvalidTimeline),
                RoomShape::Timeline { limited_exact_true } => limited_exact_true,
            };
            let step = RoomStep {
                slot,
                gap_needed: limited_exact_true && self.cursor == CursorPresence::Nonempty,
                remaining_limit: self.remaining,
            };
            self.pending = Some(step);
            return Ok(Some(step));
        }
        Ok(None)
    }

    /// The ordinary existing projection reports consumed before filtering
    /// missing identities, not the number of resulting messages. Preserve that
    /// shared per-poll allowance, including zero remaining or zero consumed.
    pub(crate) fn record_projected(
        &mut self,
        step: RoomStep,
        consumed: usize,
    ) -> Result<(), TraversalError> {
        if self.failed {
            return Err(TraversalError::Failed);
        }
        if self.pending != Some(step) {
            return self.fail(TraversalError::WrongRoom);
        }
        let Some(remaining) = self.remaining.checked_sub(consumed) else {
            return self.fail(TraversalError::BatchLimit);
        };
        self.remaining = remaining;
        self.pending = None;
        Ok(())
    }
}

#[cfg(test)]
#[path = "matrix_sync_traversal_tests.rs"]
mod tests;
