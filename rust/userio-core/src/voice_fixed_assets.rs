//! Process-local fixed speech assets prepared by the existing host producer.
use std::collections::HashMap;

pub struct FixedSpeechAsset {
    pub pcm: Vec<u8>,
    pub rate: u32,
    pub speed: Option<f64>,
}

#[derive(Default)]
pub struct FixedSpeechCache {
    rows: HashMap<String, FixedSpeechAsset>,
}

impl FixedSpeechCache {
    pub fn put(&mut self, text: String, pcm: Vec<u8>, rate: u32, speed: Option<f64>) -> Result<(), &'static str> {
        if !(1..=192000).contains(&rate) || (speed.is_some() && !matches!(rate,
            8000 | 12000 | 16000 | 24000 | 32000 | 44100 | 48000)) {
            return Err("invalid speech PCM rate/processing metadata");
        }
        self.rows.insert(text, FixedSpeechAsset { pcm, rate, speed });
        Ok(())
    }

    pub fn get(&self, text: &str) -> Option<&FixedSpeechAsset> {
        self.rows.get(text)
    }

    pub fn contains(&self, text: &str) -> bool {
        self.rows.contains_key(text)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn remove(&mut self, text: &str) -> bool {
        self.rows.remove(text).is_some()
    }
}

#[cfg(test)]
#[path = "voice_fixed_assets_tests.rs"]
mod tests;
