//! One exact shared MAX retry policy used by selected native workers.
#[path = "../../userio-core/src/connected_poll_retry.rs"]
mod shared;
pub(crate) use shared::*;

#[cfg(test)]
#[path = "connected_poll_retry_tests.rs"]
mod tests;
