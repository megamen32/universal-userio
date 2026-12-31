//! Prototype of the actual MAX Web v10 wire frame, independent of login,
//! session/device identity, sockets or provider dispatch. The explicit
//! legacy JSON socket is a separate protocol; this module never falls back.
#[path = "max_wire_lz4.rs"]
mod compressed;
#[path = "max_wire_values.rs"]
mod values;

pub use values::WireValue;

pub const MAX_PAYLOAD: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub cmd: u8,
    pub seq: i16,
    pub opcode: i16,
    pub payload: WireValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    Header,
    Budget,
    MessagePack,
    Compression,
    Unsupported,
}

/// Existing Python encode produces version 10, an uncompressed MessagePack
/// body, and a 24-bit body length. Nil at the root means no payload.
pub fn encode(frame: &Frame) -> Result<Vec<u8>, WireError> {
    let mut body = Vec::new();
    if frame.payload != WireValue::Nil {
        let mut nodes_left = values::MAX_NODES - 1;
        values::encode_value(&frame.payload, &mut body, 0, &mut nodes_left)?;
    }
    if body.len() > MAX_PAYLOAD {
        return Err(WireError::Budget);
    }
    let size = (body.len() as u32).to_be_bytes();
    let mut out = Vec::with_capacity(10 + body.len());
    out.extend_from_slice(&[10, frame.cmd]);
    out.extend_from_slice(&frame.seq.to_be_bytes());
    out.extend_from_slice(&frame.opcode.to_be_bytes());
    out.push(0);
    out.extend_from_slice(&size[1..]);
    out.extend(body);
    Ok(out)
}

pub fn decode(frame: &[u8]) -> Result<Frame, WireError> {
    if frame.len() < 10 || frame[0] != 10 {
        return Err(WireError::Header);
    }
    let size = u32::from_be_bytes([0, frame[7], frame[8], frame[9]]) as usize;
    let factor = usize::from(frame[6]);
    if size != frame.len() - 10 {
        return Err(WireError::Header);
    }
    let budget = size.checked_mul(factor.max(1)).ok_or(WireError::Budget)?;
    if size > MAX_PAYLOAD || budget > MAX_PAYLOAD {
        return Err(WireError::Budget);
    }
    let body;
    let payload = if factor == 0 {
        &frame[10..]
    } else {
        body = compressed::decode_block(&frame[10..], budget)?;
        body.as_slice()
    };
    let value = if payload.is_empty() {
        WireValue::Map(Vec::new())
    } else {
        values::decode_value(payload)?
    };
    Ok(Frame {
        cmd: frame[1],
        seq: i16::from_be_bytes([frame[2], frame[3]]),
        opcode: i16::from_be_bytes([frame[4], frame[5]]),
        payload: value,
    })
}
