//! Observe complete AudioSocket frames after the caller's successful write.
//! No I/O, call identity, delivery acknowledgement or recording authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PacketError {
    InvalidRetainedState,
}

const HEADER: usize = 3;

pub(crate) fn split(
    retained: &[u8],
    accepted: &[u8],
) -> Result<(Vec<u8>, Vec<Vec<u8>>), PacketError> {
    // At most an incomplete three-byte header or one incomplete payload
    // may carry over. A complete retained packet would be replayed.
    if retained.len() >= HEADER && retained.len() >= packet_size(retained) {
        return Err(PacketError::InvalidRetainedState);
    }
    let bytes = [retained, accepted].concat();
    let mut remaining = bytes.as_slice();
    let mut audio = Vec::new();
    while remaining.len() >= HEADER {
        let size = packet_size(remaining);
        if remaining.len() < size {
            break;
        }
        let (packet, rest) = remaining.split_at(size);
        if (0x10..=0x16).contains(&packet[0]) {
            audio.push(packet[HEADER..].to_vec());
        }
        remaining = rest;
    }
    Ok((remaining.to_vec(), audio))
}

fn packet_size(header: &[u8]) -> usize {
    HEADER + usize::from(u16::from_be_bytes([header[1], header[2]]))
}
