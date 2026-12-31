//! Bounded raw LZ4 block decoder for the MAX header's compressed body.
//! The compression factor describes the maximum output capacity, not its
//! exact length. No allocation or copy can exceed that checked capacity.
use super::WireError;

fn next(input: &[u8], cursor: &mut usize) -> Result<u8, WireError> {
    let byte = *input.get(*cursor).ok_or(WireError::Compression)?;
    *cursor += 1;
    Ok(byte)
}

fn length(input: &[u8], cursor: &mut usize, initial: usize) -> Result<usize, WireError> {
    if initial != 15 {
        return Ok(initial);
    }
    let mut value = initial;
    loop {
        let item = usize::from(next(input, cursor)?);
        value = value.checked_add(item).ok_or(WireError::Budget)?;
        if item != 255 {
            return Ok(value);
        }
    }
}

fn check_output(current: usize, added: usize, budget: usize) -> Result<(), WireError> {
    if added > budget.saturating_sub(current) {
        return Err(WireError::Budget);
    }
    Ok(())
}

pub(super) fn decode_block(input: &[u8], budget: usize) -> Result<Vec<u8>, WireError> {
    let mut cursor = 0;
    let mut output = Vec::with_capacity(budget);
    let mut last_match_start = None;
    loop {
        let token = next(input, &mut cursor)?;
        let literals = length(input, &mut cursor, usize::from(token >> 4))?;
        check_output(output.len(), literals, budget)?;
        let end = cursor.checked_add(literals).ok_or(WireError::Compression)?;
        output.extend_from_slice(input.get(cursor..end).ok_or(WireError::Compression)?);
        cursor = end;
        if cursor == input.len() {
            if last_match_start.is_some_and(|start| literals < 5 || output.len() - start < 12) {
                return Err(WireError::Compression);
            }
            return Ok(output);
        }
        let distance = usize::from(u16::from_le_bytes([
            next(input, &mut cursor)?,
            next(input, &mut cursor)?,
        ]));
        if distance == 0 || distance > output.len() {
            return Err(WireError::Compression);
        }
        let copies = length(input, &mut cursor, usize::from(token & 0x0f))?
            .checked_add(4)
            .ok_or(WireError::Budget)?;
        check_output(output.len(), copies, budget)?;
        last_match_start = Some(output.len());
        for _ in 0..copies {
            let byte = output[output.len() - distance];
            output.push(byte);
        }
        // A valid raw block has a terminal literal sequence. A match at
        // physical EOF is incomplete, not an accepted partial frame.
    }
}
