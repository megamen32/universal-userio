//! Match the recorder's monotonically accumulated track slots to already
//! retained backend track state. No meeting, owner, media or transcript data
//! crosses this pure correspondence boundary, and it grants no read authority.
const MAX_TRACKS: usize = 8; // actual Telemost receiver audio_track_limit

pub(crate) struct TrackKey {
    pub(crate) index: u64,
    pub(crate) filename: String,
}

fn slot(key: &TrackKey) -> Option<usize> {
    if !(1..=MAX_TRACKS as u64).contains(&key.index)
        || key.filename != format!("track-{}.wav", key.index)
    {
        return None;
    }
    Some((key.index - 1) as usize)
}

/// Return the earlier position for every observed track, preserving the
/// recorder's current ordering. A prior slot cannot vanish or repeat. New
/// slots are unbound to prior backend state.
pub(crate) fn prior_indices(
    previous: &[TrackKey],
    current: &[TrackKey],
) -> Option<Vec<Option<usize>>> {
    if previous.len() > MAX_TRACKS || current.len() > MAX_TRACKS {
        return None;
    }
    let mut previous_by_slot = [None; MAX_TRACKS];
    for (position, key) in previous.iter().enumerate() {
        let index = slot(key)?;
        if previous_by_slot[index].replace(position).is_some() {
            return None;
        }
    }
    let mut current_seen = [false; MAX_TRACKS];
    let mut mapping = Vec::with_capacity(current.len());
    for key in current {
        let index = slot(key)?;
        if current_seen[index] {
            return None;
        }
        current_seen[index] = true;
        mapping.push(previous_by_slot[index]);
    }
    if previous_by_slot
        .iter()
        .zip(current_seen)
        .any(|(previous, seen)| previous.is_some() && !seen)
    {
        return None;
    }
    Some(mapping)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn track(index: u64) -> TrackKey {
        TrackKey {
            index,
            filename: format!("track-{index}.wav"),
        }
    }
    #[test]
    fn reorder_and_append_keep_only_exact_existing_slots() {
        assert_eq!(
            prior_indices(&[track(2), track(1)], &[track(1), track(3), track(2)]),
            Some(vec![Some(1), None, Some(0)])
        );
        assert_eq!(prior_indices(&[], &[]), Some(vec![]));
        assert_eq!(prior_indices(&[], &[track(1)]), Some(vec![None]));
    }

    #[test]
    fn disappearing_duplicate_or_renamed_slot_refuses_entire_plan() {
        assert_eq!(prior_indices(&[track(1)], &[]), None);
        assert_eq!(prior_indices(&[track(1), track(1)], &[track(1)]), None);
        assert_eq!(prior_indices(&[track(1)], &[track(1), track(1)]), None);
        assert_eq!(prior_indices(&[], &[track(0)]), None);
        assert_eq!(prior_indices(&[], &[track(9)]), None);
        let renamed = TrackKey {
            index: 1,
            filename: "renamed.wav".into(),
        };
        assert_eq!(prior_indices(&[track(1)], &[renamed]), None);
    }
}
