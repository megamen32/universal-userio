//! Read the physical frame consumed by the legacy private incoming socket.
//! No path/socket selection, peer admission, call dispatch or authority.
use std::io::{BufRead, ErrorKind};

pub(super) const MAX_LINE: usize = 65_536; // asyncio.StreamReader default limit

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FrameEnd {
    Newline,
    Eof,
}

#[derive(Eq, PartialEq)]
pub(super) struct IncomingFrame {
    pub(super) bytes: Vec<u8>,
    pub(super) end: FrameEnd,
}

// The request can contain caller identity. Never render its bytes in Debug.
impl std::fmt::Debug for IncomingFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IncomingFrame")
            .field("end", &self.end)
            .field("byte_count", &self.bytes.len())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FrameReadError {
    TooLarge,
    Io,
}

/// Read exactly one bounded physical line; a newline is not part of the limit.
/// EOF may terminate an otherwise complete JSON request, but an I/O failure
/// never becomes EOF. The caller must close a stream after any error.
pub(super) fn read_incoming_frame(
    reader: &mut impl BufRead,
) -> Result<IncomingFrame, FrameReadError> {
    let mut bytes = Vec::new();
    loop {
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(FrameReadError::Io),
        };
        if available.is_empty() {
            return Ok(IncomingFrame {
                bytes,
                end: FrameEnd::Eof,
            });
        }
        let remaining = MAX_LINE - bytes.len();
        // Inspect at most the remaining payload plus one byte for a newline.
        let examined = &available[..available.len().min(remaining + 1)];
        if let Some(newline) = examined.iter().position(|byte| *byte == b'\n') {
            let count = newline + 1;
            bytes.extend_from_slice(&available[..count]);
            reader.consume(count);
            return Ok(IncomingFrame {
                bytes,
                end: FrameEnd::Newline,
            });
        }
        if available.len() > remaining {
            return Err(FrameReadError::TooLarge);
        }
        let count = available.len();
        bytes.extend_from_slice(available);
        reader.consume(count);
    }
}

#[cfg(test)]
#[path = "voice_incoming_receive_tests.rs"]
mod tests;
