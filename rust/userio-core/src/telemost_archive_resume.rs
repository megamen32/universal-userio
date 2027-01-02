//! A Telemost live transcription cursor counts bytes of mono s16 PCM.
//! This pure projection consumes only the cursor and the observed WAV frame
//! count. It neither admits a recording nor reads media or invokes ASR.

const BYTES_PER_FRAME: u64 = 2;

pub(crate) fn start_frame(pending_offset: u64, total_frames: u64) -> Option<u64> {
    let total_bytes = total_frames.checked_mul(BYTES_PER_FRAME)?;
    if pending_offset % BYTES_PER_FRAME != 0 || pending_offset > total_bytes {
        return None;
    }
    Some(pending_offset / BYTES_PER_FRAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_cursor_observations_project_to_whole_frames() {
        for (cursor, frames, expected) in [
            (0, 0, 0),
            (0, 32000, 0),
            (32000, 32000, 16000),
            (64000, 32000, 32000),
        ] {
            assert_eq!(start_frame(cursor, frames), Some(expected));
        }
    }

    #[test]
    fn odd_outside_or_unrepresentable_frame_counts_refuse() {
        for (cursor, frames) in [(1, 32000), (64001, 32000), (64002, 32000), (0, u64::MAX)] {
            assert_eq!(start_frame(cursor, frames), None);
        }
    }
}
