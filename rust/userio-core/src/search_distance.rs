//! Exact bounded optimal-string-alignment recurrence used by UserIO's
//! typo-tolerant message and conversation ranking. Input is already normalized.
pub fn distance(a: &str, b: &str, maximum: usize) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let cutoff = maximum.saturating_add(1);
    if a.len().abs_diff(b.len()) > maximum {
        return cutoff;
    }
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut before: Option<Vec<usize>> = None;
    for (offset, x) in a.iter().enumerate() {
        let i = offset + 1;
        let mut row = Vec::with_capacity(b.len() + 1);
        row.push(i);
        for (offset, y) in b.iter().enumerate() {
            let j = offset + 1;
            let mut value = (row[j - 1] + 1)
                .min(previous[j] + 1)
                .min(previous[j - 1] + if x == y { 0 } else { 1 });
            if let Some(ref earlier) = before {
                if i > 1 && j > 1 && *x == b[j - 2] && a[i - 2] == *y {
                    value = value.min(earlier[j - 2] + 1);
                }
            }
            row.push(value);
        }
        if row.iter().copied().min().unwrap_or(0) > maximum {
            return cutoff;
        }
        before = Some(previous);
        previous = row;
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
