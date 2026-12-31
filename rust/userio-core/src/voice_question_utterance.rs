//! Existing private question-call PCM endpoint. No speech/provider effects.
fn rms(pcm: &[u8]) -> f64 {
    let count = pcm.len() / 2;
    if count == 0 {
        return 0.;
    }
    // Python array("h"), ignoring a partial sample for RMS only.
    let sum: u64 = pcm
        .chunks_exact(2)
        .map(|p| {
            let v = i64::from(i16::from_ne_bytes([p[0], p[1]]));
            (v * v) as u64
        })
        .sum();
    (sum as f64 / count as f64).sqrt()
}

pub struct VoiceQuestionUtterance {
    pcm: Vec<u8>,
    silence: f64,
    voiced_rms: f64,
    end_silence: f64,
    max_utterance: f64,
}
impl VoiceQuestionUtterance {
    pub fn new(voiced_rms: f64, end_silence: f64, max_utterance: f64) -> Self {
        Self {
            pcm: Vec::new(),
            silence: 0.,
            voiced_rms,
            end_silence,
            max_utterance,
        }
    }
    pub fn push(&mut self, chunk: &[u8]) -> Option<Vec<u8>> {
        let voiced = rms(chunk) >= self.voiced_rms;
        if self.pcm.is_empty() && !voiced {
            return None;
        }
        self.pcm.extend_from_slice(chunk);
        self.silence = if voiced {
            0.
        } else {
            self.silence + chunk.len() as f64 / 16000.
        };
        if self.silence >= self.end_silence || self.pcm.len() as f64 / 16000. >= self.max_utterance
        {
            self.silence = 0.;
            return Some(std::mem::take(&mut self.pcm));
        }
        None
    }
    pub fn pending_pcm(&self) -> &[u8] {
        &self.pcm
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn frame(level: i16) -> Vec<u8> {
        level.to_ne_bytes().repeat(160)
    }
    #[test]
    fn exact_question_initial_silence_endpoint_and_partial() {
        let mut state = VoiceQuestionUtterance::new(200., 0.04, 12.);
        let quiet = frame(199);
        let voice = frame(200);
        let silence = frame(0);
        assert!(state.push(&quiet).is_none());
        assert!(state.pending_pcm().is_empty());
        assert!(state.push(&voice).is_none());
        assert!(state.push(&silence).is_none());
        assert_eq!(state.pending_pcm(), [&voice[..], &silence[..]].concat());
        assert_eq!(
            state.push(&silence).unwrap(),
            [&voice[..], &silence[..], &silence[..]].concat()
        );
        assert!(state.pending_pcm().is_empty());
    }
}
