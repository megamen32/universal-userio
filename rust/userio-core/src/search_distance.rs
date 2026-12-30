//! Exact bounded optimal-string-alignment recurrence used by UserIO's
//! typo-tolerant message and conversation ranking. Input is already normalized.
pub fn distance(a: &str, b: &str, maximum: usize) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let cutoff = maximum.saturating_add(1);
    if a.len().abs_diff(b.len()) > maximum {
        return cutoff;
    }
    if a.is_empty() || b.is_empty() {
        return a.len().max(b.len());
    }
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut before = vec![0; b.len() + 1];
    let mut row = vec![0; b.len() + 1];
    for (offset, x) in a.iter().enumerate() {
        let i = offset + 1;
        row[0] = i;
        let mut row_min = i;
        for (offset, y) in b.iter().enumerate() {
            let j = offset + 1;
            let mut value = (row[j - 1] + 1)
                .min(previous[j] + 1)
                .min(previous[j - 1] + if x == y { 0 } else { 1 });
            if i > 1 && j > 1 && *x == b[j - 2] && a[i - 2] == *y {
                value = value.min(before[j - 2] + 1);
            }
            row[j] = value;
            row_min = row_min.min(value);
        }
        if row_min > maximum {
            return cutoff;
        }
        // Rotate the rows without reallocating; before is the row two steps
        // earlier when the next iteration evaluates an adjacent transposition.
        std::mem::swap(&mut before, &mut previous);
        std::mem::swap(&mut previous, &mut row);
    }
    previous[b.len()]
}

/// Candidate-local fuzzy ranking over already prepared words and exact-hit
/// flags. Query scope, index lookup, paging and row revalidation stay outside.
pub fn fuzzy_score(tokens: &[&str], exact: &[bool], words: &[&str]) -> Option<usize> {
    if tokens.len() != exact.len() {
        return None;
    }
    let words: Vec<_> = words.iter().map(|word| (*word, word.chars().count())).collect();
    let mut score = 0usize;
    for (token, matched) in tokens.iter().zip(exact) {
        if *matched {
            continue;
        }
        let length = token.chars().count();
        if length < 4 {
            return None;
        }
        let maximum = if length >= 9 { 2 } else { 1 };
        let best = words.iter()
            .filter(|(_, length_word)| length.abs_diff(*length_word) <= maximum)
            .map(|(word, _)| distance(token, word, maximum))
            .min().unwrap_or(99);
        if best > maximum {
            return None;
        }
        score = score.checked_add(best)?;
    }
    // Preserve the reference's zero and legacy sentinel rejection.
    (score != 0 && score != 99).then_some(score)
}

/// Prepared MATCH parameters only, not SQL. Input is already tokenized by
/// the existing Python normalization boundary; use Unicode scalar lengths
/// and preserve exact-term order (including duplicates), sorted unique fuzzy
/// trigrams, and literal quotation.
pub fn fts_terms(tokens: &[&str]) -> (String, String) {
    use std::collections::BTreeSet;
    fn quoted(term: &str) -> String {
        let mut literal = String::new();
        literal.push('"');
        for character in term.chars() {
            if character == '"' {
                literal.push('"');
            }
            literal.push(character);
        }
        literal.push('"');
        literal
    }
    let mut exact = Vec::new();
    let mut trigrams = BTreeSet::new();
    for token in tokens {
        let chars: Vec<char> = token.chars().collect();
        if chars.len() >= 3 {
            exact.push(quoted(token));
        }
        if chars.len() >= 6 {
            for trigram in chars.windows(3) {
                trigrams.insert(trigram.iter().copied().collect::<String>());
            }
        }
    }
    let fuzzy = trigrams.iter().map(|term| quoted(term)).collect::<Vec<_>>();
    (exact.join(" AND "), fuzzy.join(" OR "))
}

#[cfg(test)]
mod tests {
    use super::distance;

    #[test]
    fn reused_rows_preserve_unicode_transpositions_and_cutoffs() {
        for (a, b, maximum, expected) in [
            ("", "", 0, 0),
            ("", "ёж", 2, 2),
            ("ёж", "", 1, 2),
            ("☃a", "a☃", 1, 1),
            ("abcde", "badce", 2, 2),
            ("abcde", "badce", 1, 2),
            ("ca", "abc", 3, 3),
            ("aaaa", "bbbb", 1, 2),
            ("é", "e\u{301}", 2, 2),
            ("abc", "abc", 0, 0),
        ] {
            assert_eq!(distance(a, b, maximum), expected, "{a:?} {b:?} {maximum}");
        }
    }
}
