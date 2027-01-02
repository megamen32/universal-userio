//! One monotonic budget for transmitting an already selected response.
//! No request, retry, listener or credential is created here. Partial writes
//! advance only the unsent suffix; a timeout terminates the transmission.
use std::{
    io,
    time::{Duration, Instant},
};

pub(super) fn write_response_before(
    mut bytes: &[u8],
    deadline: Instant,
    mut now: impl FnMut() -> Instant,
    mut write: impl FnMut(&[u8], Duration) -> io::Result<usize>,
) -> io::Result<()> {
    while !bytes.is_empty() {
        let remaining = deadline
            .checked_duration_since(now())
            .filter(|value| !value.is_zero())
            .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))?;
        match write(bytes, remaining) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero)),
            Ok(n) if n <= bytes.len() => bytes = &bytes[n..],
            Ok(_) => return Err(io::Error::from(io::ErrorKind::InvalidData)),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    // A final syscall may finish at or after the deadline due to scheduling.
    // Bytes already written are never resent; report the deadline honestly.
    if now() >= deadline {
        return Err(io::Error::from(io::ErrorKind::TimedOut));
    }
    Ok(())
}
#[cfg(test)]
#[path = "receiver_write_deadline_tests.rs"]
mod tests;
