//! The actual worker's per-track frame cursor and shared PCM16 silence test.
pub const CHUNK_SECONDS: u64 = 60;
pub const JOB_SECONDS: f64 = 1100.0;

pub fn voice_digital_silence(pcm: &[u8]) -> Result<bool, &'static str> {
    if pcm.len() % 2 != 0 {
        return Err("invalid PCM16 frame");
    }
    if pcm.is_empty() {
        return Ok(true);
    }
    let samples = || {
        pcm.chunks_exact(2)
            .map(|p| i16::from_le_bytes([p[0], p[1]]))
    };
    // audioop.avg floors negative means; audioop.bias wraps signed PCM16.
    let count = (pcm.len() / 2) as i128;
    let mean = (samples().map(i128::from).sum::<i128>().div_euclid(count)) as i16;
    Ok(samples().all(|sample| sample.wrapping_sub(mean).unsigned_abs() <= 1))
}

pub struct VoiceTranscriptionCursor {
    rate: u32,
    position: u64,
}

impl VoiceTranscriptionCursor {
    pub fn new(rate: u32) -> Result<Self, &'static str> {
        if !matches!(rate, 8000 | 12000 | 16000 | 24000 | 32000 | 44100 | 48000) {
            return Err("invalid transcription rate");
        }
        Ok(Self { rate, position: 0 })
    }
    pub fn next(&mut self, pcm: &[u8], elapsed: f64) -> Result<(f64, f64, bool), &'static str> {
        if !elapsed.is_finite() || elapsed < 0.0 {
            return Err("invalid transcription elapsed time");
        }
        if elapsed > JOB_SECONDS {
            return Err("transcription deadline");
        }
        if pcm.is_empty() || pcm.len() % 2 != 0 {
            return Err("invalid transcription chunk");
        }
        let frames = (pcm.len() / 2) as u64;
        if frames > CHUNK_SECONDS * u64::from(self.rate) {
            return Err("transcription chunk exceeds bound");
        }
        let end = self
            .position
            .checked_add(frames)
            .ok_or("transcription frame overflow")?;
        if end > 2 * 3600 * u64::from(self.rate) {
            return Err("transcription track exceeds bound");
        }
        let result = (
            self.position as f64 / f64::from(self.rate),
            frames as f64 / f64::from(self.rate),
            !voice_digital_silence(pcm)?,
        );
        self.position = end;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|x| x.to_le_bytes()).collect()
    }
    #[test]
    fn exact_dc_corrected_silence_and_wrap() {
        for values in [
            [100, 100, 100, 100],
            [-32768, -32768, -32768, -32768],
            [-2, -1, -2, -1],
        ] {
            assert!(voice_digital_silence(&pcm(&values)).unwrap());
        }
        assert!(!voice_digital_silence(&pcm(&[-32768, 32767])).unwrap());
        assert!(!voice_digital_silence(&pcm(&[-100, 100])).unwrap());
        assert!(voice_digital_silence(&[]).unwrap());
        assert!(voice_digital_silence(&[0]).is_err());
    }
    #[test]
    fn independent_track_offsets_preserve_silent_time_and_deadline() {
        let mut caller = VoiceTranscriptionCursor::new(8000).unwrap();
        let mut assistant = VoiceTranscriptionCursor::new(8000).unwrap();
        let quiet = pcm(&[100, 100, 100, 100]);
        let voice = pcm(&[100, -100, 100, -100]);
        assert_eq!(caller.next(&quiet, 0.0), Ok((0.0, 4.0 / 8000.0, false)));
        assert_eq!(
            caller.next(&voice, 1100.0),
            Ok((4.0 / 8000.0, 4.0 / 8000.0, true))
        );
        assert_eq!(assistant.next(&voice, 1.0), Ok((0.0, 4.0 / 8000.0, true)));
        assert_eq!(caller.next(&voice, 1100.001), Err("transcription deadline"));
        assert!(caller.next(&[0], 0.0).is_err());
    }
}
