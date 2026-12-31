//! Existing one audio-capture VAD owner. Does not publish or interrupt anything.
use std::collections::VecDeque;

fn frame_rms(pcm: &[u8]) -> Result<i64, &'static str> {
    if pcm.len() % 2 != 0 {
        return Err("not a whole number of PCM16 samples");
    }
    if pcm.is_empty() {
        return Ok(0);
    }
    // audioop.rms uses a double sum, followed by integer truncation.
    let sum: f64 = pcm
        .chunks_exact(2)
        .map(|p| {
            let v = f64::from(i16::from_ne_bytes([p[0], p[1]]));
            v * v
        })
        .sum();
    Ok((sum / (pcm.len() / 2) as f64).sqrt() as i64)
}

pub struct VoiceVadDetector {
    threshold: i64,
    start_frames: usize,
    soft_threshold: i64,
    soft_start_frames: usize,
    end_silence_frames: usize,
    max_frames: usize,
    pre_roll: VecDeque<Vec<u8>>,
    frames: Vec<Vec<u8>>,
    loud_frames: usize,
    soft_loud_frames: usize,
    silent_frames: usize,
    started: bool,
}
impl VoiceVadDetector {
    pub fn new(
        threshold: i64,
        start_frames: usize,
        soft_threshold: i64,
        soft_start_frames: usize,
        end_silence_frames: usize,
        max_frames: usize,
    ) -> Self {
        Self {
            threshold,
            start_frames,
            soft_threshold,
            soft_start_frames,
            end_silence_frames,
            max_frames,
            pre_roll: VecDeque::new(),
            frames: Vec::new(),
            loud_frames: 0,
            soft_loud_frames: 0,
            silent_frames: 0,
            started: false,
        }
    }
    pub fn started(&self) -> bool {
        self.started
    }
    pub fn soft_threshold(&self) -> i64 {
        self.soft_threshold
    }
    pub fn is_soft_loud(&self, pcm: &[u8]) -> Result<bool, &'static str> {
        Ok(frame_rms(pcm)? >= self.soft_threshold)
    }
    pub fn pending_pcm(&self) -> Vec<u8> {
        self.frames.concat()
    }
    pub fn reset(&mut self) {
        self.pre_roll.clear();
        self.frames.clear();
        self.loud_frames = 0;
        self.soft_loud_frames = 0;
        self.silent_frames = 0;
        self.started = false;
    }
    pub fn push(&mut self, pcm: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
        let level = frame_rms(pcm)?;
        let loud = level >= self.threshold;
        let soft_loud = level >= self.soft_threshold;
        if !self.started {
            let max_roll = 10.max(self.soft_start_frames);
            if self.pre_roll.len() == max_roll {
                self.pre_roll.pop_front();
            }
            self.pre_roll.push_back(pcm.to_vec());
            self.loud_frames = if loud { self.loud_frames + 1 } else { 0 };
            self.soft_loud_frames = if soft_loud {
                self.soft_loud_frames + 1
            } else {
                0
            };
            if self.loud_frames >= self.start_frames
                || self.soft_loud_frames >= self.soft_start_frames
            {
                self.started = true;
                self.frames.extend(self.pre_roll.drain(..));
            }
            return Ok(None);
        }
        self.frames.push(pcm.to_vec());
        self.silent_frames = if soft_loud { 0 } else { self.silent_frames + 1 };
        if self.silent_frames >= self.end_silence_frames || self.frames.len() >= self.max_frames {
            let retained = self.frames.len().saturating_sub(self.silent_frames);
            let utterance = self.frames[..retained].concat();
            self.reset();
            return Ok(Some(utterance));
        }
        Ok(None)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn frame(level: i16) -> Vec<u8> {
        level.to_ne_bytes().repeat(160)
    }
    #[test]
    fn exact_preroll_endpoint_and_pending_eof() {
        let mut detector = VoiceVadDetector::new(240, 2, 80, 3, 2, 600);
        let silence = frame(0);
        let hard = frame(1000);
        let soft = frame(100);
        for value in [&silence, &hard, &hard, &silence, &hard, &silence] {
            assert!(detector.push(value).unwrap().is_none());
        }
        assert!(detector.started());
        assert_eq!(
            detector.push(&silence).unwrap().unwrap(),
            [&silence[..], &hard[..], &hard[..], &silence[..], &hard[..]].concat()
        );
        assert!(!detector.started());
        for value in [&soft, &soft, &soft, &silence] {
            assert!(detector.push(value).unwrap().is_none());
        }
        assert!(detector.started());
        assert_eq!(
            detector.pending_pcm(),
            [&soft[..], &soft[..], &soft[..], &silence[..]].concat()
        );
        detector.reset();
        assert!(!detector.started());
        assert!(detector.pending_pcm().is_empty());
        assert!(detector.push(&[1]).is_err());
    }
}
