//! Per-call media routing state; transport, recording and code monitor effects stay at the host.
use crate::voice_resample::{resample, RateState};

#[derive(Default)]
pub struct IncomingMedia {
    archive_state: Option<RateState>,
    recognition_state: Option<RateState>,
}

impl IncomingMedia {
    pub fn classify(kind: u8) -> Option<i32> {
        match kind {
            0 => Some(0),
            0x10 => Some(8000),
            0x11 => Some(12000),
            0x12 => Some(16000),
            0x13 => Some(24000),
            0x14 => Some(32000),
            0x15 => Some(44100),
            0x16 => Some(48000),
            _ => None,
        }
    }

    pub fn redact(pcm: &[u8], rate: i32, active: bool) -> Result<(Vec<u8>,Option<Vec<u8>>), &'static str> {
        if !active {
            return Ok((pcm.to_vec(),None));
        }
        let monitor = if rate==8000 { pcm.to_vec() } else { resample(pcm,rate,8000,None)?.0 };
        Ok((vec![0;pcm.len()],Some(monitor)))
    }

    pub fn partial(pcm: &[u8], active: bool) -> Vec<u8> {
        let size=pcm.len()/2*2;
        if active { vec![0;size] } else { pcm[..size].to_vec() }
    }

    pub fn archive(&mut self, pcm: &[u8], source: i32, target: i32) -> Result<Vec<u8>, &'static str> {
        if source==target {
            return Ok(pcm.to_vec());
        }
        let (output,state)=resample(pcm,source,target,self.archive_state)?;
        self.archive_state=Some(state);
        Ok(output)
    }

    pub fn recognition(&mut self, pcm: &[u8], source: i32) -> Result<Vec<u8>, &'static str> {
        if source==8000 {
            return Ok(pcm.to_vec());
        }
        let (output,state)=resample(pcm,source,8000,self.recognition_state)?;
        self.recognition_state=Some(state);
        Ok(output)
    }
}

#[cfg(test)]
#[path = "voice_incoming_media_tests.rs"]
mod tests;
