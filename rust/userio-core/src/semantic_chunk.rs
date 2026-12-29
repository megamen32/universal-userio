//! Partition already Python-normalized text into exactly the legacy chunks.
//! No model, owner, checkpoint, hash or provider effects are owned here.

/// Split by Unicode scalar count, preferring the last ASCII separator before
/// the limit only if it leaves at least half a chunk. The input is already
/// collapsed by Python split/join, so no Unicode whitespace policy moves here.
pub fn partition(text: &str, size: usize) -> Option<Vec<&str>> {
    if size == 0 || text.starts_with(' ') || text.ends_with(' ') || text.contains("  ") {
        return None;
    }
    let mut positions: Vec<usize> = text.char_indices().map(|(offset, _)| offset).collect();
    positions.push(text.len());
    let count = positions.len() - 1;
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < count {
        let remaining = count - start;
        if remaining <= size {
            chunks.push(&text[positions[start]..]);
            break;
        }
        let cut = (start..start + size).rev()
            .find(|&index| text.as_bytes()[positions[index]] == b' ')
            .filter(|&index| index - start >= size / 2)
            .unwrap_or(start + size);
        chunks.push(&text[positions[start]..positions[cut]]);
        start = cut;
        // A split exactly at a separator skips the one collapsed space.
        if start < count && text.as_bytes()[positions[start]] == b' ' {
            start += 1;
        }
    }
    Some(chunks)
}
