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
