//! Per-stream AudioSocket packet producer for the existing host writer.
use std::collections::VecDeque;

pub struct PlaybackPacketizer {
    kind: u8,
    size: usize,
    pending: VecDeque<u8>,
    finished: bool,
}

impl PlaybackPacketizer {
    pub fn new(rate: u32) -> Result<Self, &'static str> {
        let kind = match rate {
            8000 => 0x10,
            12000 => 0x11,
            16000 => 0x12,
            24000 => 0x13,
            32000 => 0x14,
            44100 => 0x15,
            48000 => 0x16,
            _ => return Err("unsupported transport audio rate"),
        };
        Ok(Self {
            kind,
            size: (rate * 2 / 50) as usize,
            pending: VecDeque::new(),
            finished: false,
        })
    }

    pub fn push(&mut self, pcm: &[u8]) -> Result<(), &'static str> {
        if self.finished {
            return Err("playback packetizer already finished");
        }
        self.pending
            .try_reserve(pcm.len())
            .map_err(|_| "playback allocation failed")?;
        self.pending.extend(pcm.iter().copied());
        Ok(())
    }

    fn packet(&mut self, count: usize, pad: bool) -> Vec<u8> {
        let payload_size = if pad { self.size } else { count };
        let mut output = Vec::with_capacity(payload_size + 3);
        output.push(self.kind);
        output.extend_from_slice(&(payload_size as u16).to_be_bytes());
        output.extend(self.pending.drain(..count));
        output.resize(payload_size + 3, 0);
        output
    }

    pub fn next_packet(&mut self) -> Option<Vec<u8>> {
        if self.finished || self.pending.len() < self.size {
            None
        } else {
            Some(self.packet(self.size, true))
        }
    }

    fn finish(&mut self, pad: bool) -> Result<Option<Vec<u8>>, &'static str> {
        if self.pending.len() >= self.size {
            return Err("full playback packets must be drained before finish");
        }
        self.finished = true;
        let count = self.pending.len();
        Ok(if count == 0 {
            None
        } else {
            Some(self.packet(count, pad))
        })
    }
    /// Ordinary live playback pads to one complete 20 ms frame.
    pub fn finish_packet(&mut self) -> Result<Option<Vec<u8>>, &'static str> {
        self.finish(true)
    }

    /// The existing private question gateway sends the actual short final PCM.
    pub fn finish_unpadded_packet(&mut self) -> Result<Option<Vec<u8>>, &'static str> {
        self.finish(false)
    }
}

#[cfg(test)]
#[path = "voice_playback_packetizer_tests.rs"]
mod tests;
