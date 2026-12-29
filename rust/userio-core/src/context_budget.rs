//! Model-neutral context budget. Python passes its already-coerced and
//! stripped string to preserve Python lexical semantics exactly.
pub fn estimated_tokens(text: &str) -> usize {
    let (mut ascii, mut other) = (0usize, 0usize);
    for character in text.chars() {
        if character.is_ascii() {
            ascii += 1;
        } else {
            other += 1;
        }
    }
    ascii.div_ceil(3) + other
}

/// Longest Unicode-codepoint prefix whose same token estimate fits the limit.
/// Token cost is monotonic, so walk once instead of rescanning prefixes.
pub fn prefix_for_tokens(text: &str, limit: usize) -> &str {
    if limit == 0 {
        return "";
    }
    let (mut ascii, mut other, mut end) = (0usize, 0usize, 0usize);
    for (offset, character) in text.char_indices() {
        if character.is_ascii() {
            ascii += 1;
        } else {
            other += 1;
        }
        if ascii.div_ceil(3) + other > limit {
            break;
        }
        end = offset + character.len_utf8();
    }
    &text[..end]
}

/// Ordered equal-share allocation used by bounded_conversation_context.
///
/// Keep the legacy remainder behavior: if a round satisfies no need and
/// the remaining budget cannot fund another full round, leave it unspent.
pub fn allocate_tokens(needs: &[usize], mut available: usize) -> Vec<usize> {
    let mut allocations = vec![0; needs.len()];
    let mut pending: Vec<usize> = (0..needs.len()).collect();
    while !pending.is_empty() && available > 0 {
        let share = (available / pending.len()).max(1);
        let mut satisfied = Vec::new();
        for &index in &pending {
            let grant = share.min(needs[index] - allocations[index]).min(available);
            allocations[index] += grant;
            available -= grant;
            if allocations[index] >= needs[index] {
                satisfied.push(index);
            }
            if available == 0 {
                break;
            }
        }
        // Both lists are ascending; remove exactly the satisfied members.
        pending.retain(|index| satisfied.binary_search(index).is_err());
        if satisfied.is_empty() && available < pending.len() {
            break;
        }
    }
    allocations
}

/// Select the maximal newest suffix for which serialized metadata and list
/// framing leave a positive body-token budget. Candidate order is durable
/// caller order; bodies, authority and attachment reads remain outside.
pub fn select_suffix(metadata: &[&str], token_limit: usize) -> (usize, usize) {
    let mut start = metadata.len();
    let mut metadata_tokens = 0usize;
    let mut available = 0usize;
    for (index, item) in metadata.iter().enumerate().rev() {
        let Some(total) = metadata_tokens.checked_add(estimated_tokens(item)) else {
            break;
        };
        // Non-empty JSON array contains two brackets and count-1 commas.
        // Every framing character is ASCII, so its estimate is ceil((count+1)/3).
        let framing = (metadata.len() - index + 1).div_ceil(3);
        let Some(cost) = total.checked_add(framing) else {
            break;
        };
        if cost >= token_limit {
            break;
        }
        start = index;
        metadata_tokens = total;
        available = token_limit - cost;
    }
    (start, available)
}
