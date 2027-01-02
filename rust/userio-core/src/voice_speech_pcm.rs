//! Speech preparation of already decoded samples, not a file or provider
//! parser. The existing caller owns WAV decoding, resampling, and playback.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PcmError {
    UnsupportedWidth,
    UnsupportedChannels,
    InvalidSamples,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Quality {
    Ready = 0,
    Stub = 1,
    SilentOrInvalid = 2,
    Capacity = 3,
}

fn sample(source: &[u8]) -> i16 {
    // Match audioop.lin2lin for signed PCM at each supported width:
    // widening shifts left; narrowing takes the signed high bits.
    match source {
        [a] => i16::from(*a as i8) << 8,
        [a, b] => i16::from_le_bytes([*a, *b]),
        [a, b, c] => (i32::from_le_bytes([0, *a, *b, *c]) >> 16) as i16,
        [a, b, c, d] => (i32::from_le_bytes([*a, *b, *c, *d]) >> 16) as i16,
        _ => unreachable!("sample width checked before iteration"),
    }
}

pub fn convert_pcm(pcm: &[u8], width: u8, channels: u8) -> Result<Vec<u8>, PcmError> {
    if !matches!(width, 1..=4) {
        return Err(PcmError::UnsupportedWidth);
    }
    if !matches!(channels, 1 | 2) {
        return Err(PcmError::UnsupportedChannels);
    }
    let width = usize::from(width);
    let frame = width * usize::from(channels);
    if pcm.len() % frame != 0 {
        return Err(PcmError::InvalidSamples);
    }
    let bytes = (pcm.len() / frame)
        .checked_mul(2)
        .ok_or(PcmError::InvalidSamples)?;
    let mut mono = Vec::new();
    mono.try_reserve_exact(bytes)
        .map_err(|_| PcmError::InvalidSamples)?;
    for input in pcm.chunks_exact(frame) {
        let first = sample(&input[..width]);
        let value = if channels == 1 {
            first
        } else {
            // audioop.tomono(..., 0.5, 0.5) floors negative as well as
            // positive odd sums, rather than truncating toward zero.
            let second = sample(&input[width..]);
            (i32::from(first) + i32::from(second)).div_euclid(2) as i16
        };
        mono.extend_from_slice(&value.to_le_bytes());
    }
    Ok(mono)
}

/// Original 8k validation copy, not playback data; the original caller keeps
/// its native SpeechPCM and sample rate. Integer energy comparison matches
/// floor(RMS) >= 50, including exact threshold and negative full scale.
pub fn quality(native_len: usize, checked: &[u8], text_len: usize) -> (Quality, usize) {
    let floor = if text_len == 0 {
        30000
    } else {
        text_len.saturating_mul(450).clamp(3200, 60000)
    };
    if checked.len() < floor {
        return (Quality::Stub, floor);
    }
    if native_len % 2 != 0 || checked.len() % 2 != 0 {
        return (Quality::SilentOrInvalid, floor);
    }
    let count = checked.len() as u128 / 2;
    let mut energy = 0u128;
    let mut peak = 0u32;
    for bytes in checked.chunks_exact(2) {
        let signed = i32::from(i16::from_le_bytes([bytes[0], bytes[1]]));
        let magnitude = signed.unsigned_abs();
        peak = peak.max(magnitude);
        energy += u128::from(magnitude) * u128::from(magnitude);
    }
    if energy < count * 2500 || peak < 200 {
        return (Quality::SilentOrInvalid, floor);
    }
    if checked.len() > 960000 {
        return (Quality::Capacity, floor);
    }
    (Quality::Ready, floor)
}

#[cfg(test)]
#[path = "voice_speech_pcm_tests.rs"]
mod tests;
