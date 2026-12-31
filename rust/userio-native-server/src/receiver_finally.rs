//! Receiver lifecycle: the existing bounded drain is a finally effect.
//! No listener, request admission, concurrency or cancellation is created.
use std::io;

pub(super) fn run_accept_and_drain(
    accept: impl FnOnce() -> io::Result<()>,
    drain: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let loop_result = accept();
    // Always settle the already-owned drain after the accept loop stops,
    // including fatal errors; cleanup cannot make an earlier failure clean.
    let drain_result = drain();
    loop_result.and(drain_result)
}

#[cfg(test)]
#[path = "receiver_finally_tests.rs"]
mod tests;
