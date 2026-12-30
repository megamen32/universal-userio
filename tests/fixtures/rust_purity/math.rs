use core::cmp::max;
use crate::model::Counter;

pub fn next(counter: &Counter, delta: usize) -> usize {
    max(counter.value.saturating_add(delta), 1)
}
