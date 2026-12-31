//! Pure selection for the legacy Telemost meeting-list metadata response.
//! Input records have already crossed the caller's existing owner boundary.
//! No record lookup, path construction, owner inference or provider effect.
pub(crate) const LIST_LIMIT: usize = 50;

pub(crate) fn newest_first(started_at: &[f64]) -> Option<Vec<usize>> {
    if started_at.iter().any(|time| !time.is_finite()) {
        return None;
    }
    let mut indices: Vec<_> = (0..started_at.len()).collect();
    // Python sorted(..., reverse=True) is stable, including equal timestamps
    // and signed zero. Compare numerically, not by floating-point bit order.
    indices.sort_by(|&left, &right| {
        started_at[right].partial_cmp(&started_at[left]).expect("finite times")
    });
    indices.truncate(LIST_LIMIT);
    Some(indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_descending_including_ties_and_signed_zero() {
        assert_eq!(
            newest_first(&[0.0, 5.0, 5.0, -0.0, -1.0]),
            Some(vec![1, 2, 0, 3, 4])
        );
    }

    #[test]
    fn legacy_bound_is_applied_after_sort_not_before() {
        let times: Vec<_> = (0..65).map(f64::from).collect();
        let indices = newest_first(&times).unwrap();
        assert_eq!(indices.len(), 50);
        assert_eq!(indices[0], 64);
        assert_eq!(indices[49], 15);
    }

    #[test]
    fn empty_is_not_a_missing_observation_and_invalid_time_refuses() {
        assert_eq!(newest_first(&[]), Some(vec![]));
        for time in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(newest_first(&[0.0, time]), None);
        }
    }
}
