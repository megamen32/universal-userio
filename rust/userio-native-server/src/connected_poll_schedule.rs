//! The one private positional schedule source shared with the retained configured-owner selection.
#[path = "../../userio-core/src/connected_poll_schedule.rs"]
mod shared;
pub(crate) use shared::{ConnectedPollBatch, ConnectedPollCursor};

#[cfg(test)]
#[path = "connected_poll_schedule_tests.rs"]
mod tests;
