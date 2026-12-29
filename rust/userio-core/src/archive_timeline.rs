//! Numeric-only transcript timeline projection. Direction labels and stable
//! segment indices come from the caller; no transcript, PCM or file access.
use crate::command::keys;
use serde_json::{json, Value};
use std::collections::BTreeSet;

struct Boundary {
    time: f64,
    bits: u64,
    role: usize,
    index: usize,
    starts: bool,
}

pub(crate) fn evaluate(input: &Value) -> Option<Value> {
    if !keys(input, &["caller", "assistant"]) {
        return None;
    }
    let mut boundaries = Vec::new();
    for (role, key) in ["caller", "assistant"].into_iter().enumerate() {
        for (index, interval) in input[key].as_array()?.iter().enumerate() {
            let pair = interval.as_array()?;
            if pair.len() != 2 {
                return None;
            }
            // Exact IEEE-754 bits avoid decimal JSON parser round-off.
            let start = f64::from_bits(pair[0].as_u64()?);
            let end = f64::from_bits(pair[1].as_u64()?);
            if !(start.is_finite() && end.is_finite() && 0.0 <= start && start < end) {
                return None;
            }
            let start_bits = if start == 0.0 { 0 } else { start.to_bits() };
            boundaries.push(Boundary { time: start, bits: start_bits, role, index, starts: true });
            boundaries.push(Boundary { time: end, bits: end.to_bits(), role, index, starts: false });
        }
    }
    // Finite timestamps permit numeric ordering (including -0 == +0), as in
    // the previous Python sorted set. All events at a shared boundary settle
    // before the following half-open interval; touching segments do not overlap.
    boundaries.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap());
    let mut active: [BTreeSet<usize>; 2] = Default::default();
    let mut rows = Vec::new();
    let mut pos = 0;
    while pos < boundaries.len() {
        let begin = boundaries[pos].time;
        let begin_bits = boundaries[pos].bits;
        while pos < boundaries.len() && boundaries[pos].time == begin {
            let event = &boundaries[pos];
            if event.starts {
                active[event.role].insert(event.index);
            } else {
                active[event.role].remove(&event.index);
            }
            pos += 1;
        }
        if pos == boundaries.len() {
            break;
        }
        // Sorting active indices keeps original per-track ordering even if
        // the supplied intervals arrived out of chronological order.
        if !active[0].is_empty() || !active[1].is_empty() {
            rows.push(json!({"start":begin_bits,"end":boundaries[pos].bits,
                             "caller":active[0],"assistant":active[1]}));
        }
    }
    Some(json!({"rows":rows}))
}
