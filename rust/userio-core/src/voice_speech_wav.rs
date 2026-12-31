//! Decode the already-loaded RIFF/WAVE speech bytes, with no path, device,
//! provider or recording access. PCM normalization remains the shared core.
use crate::voice_speech_pcm::{convert_pcm, PcmError};

pub(crate) const PCM_SUBTYPE: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WavError {
    InvalidHeader,
    MissingFormatOrData,
    DataBeforeFormat,
    UnsupportedFormat,
    InvalidChannels,
    InvalidWidth,
    InvalidRate,
    InvalidSamples,
    Truncated,
}

#[derive(Clone, Copy)]
struct Format {
    channels: u16,
    width: u32,
    rate: u32,
}

fn u16_le(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn u32_le(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Same format fields as Python3.12 wave: PCM or extensible PCM GUID,
/// bits rounded up to whole sample bytes. Byte rate, block-align, valid-bit
/// count and channel mask do not override the frame size used by wave.
fn format(bytes: &[u8]) -> Result<Format, WavError> {
    if bytes.len() < 16 {
        return Err(WavError::Truncated);
    }
    match u16_le(bytes) {
        1 => {}
        0xfffe => {
            if bytes.len() < 40 {
                return Err(WavError::Truncated);
            }
            if bytes[24..40] != PCM_SUBTYPE {
                return Err(WavError::UnsupportedFormat);
            }
        }
        _ => return Err(WavError::UnsupportedFormat),
    }
    let channels = u16_le(&bytes[2..]);
    if channels == 0 {
        return Err(WavError::InvalidChannels);
    }
    let width = (u32::from(u16_le(&bytes[14..])) + 7) / 8;
    if width == 0 {
        return Err(WavError::InvalidWidth);
    }
    let rate = u32_le(&bytes[4..]);
    Ok(Format {
        channels,
        width,
        rate,
    })
}

/// Use at most the declared RIFF extent and bytes actually provided. Skip
/// unknown padded chunks without copying; each step advances at least eight
/// bytes. As wave.readframes does, round the first data chunk down to whole
/// declared frames; a missing complete frame refuses rather than treating a
/// truncated speech response as ready. No final data pad is required.
pub fn decode_wave(content: &[u8]) -> Result<(Vec<u8>, u32), WavError> {
    if content.len() < 12 || &content[..4] != b"RIFF" || &content[8..12] != b"WAVE" {
        return Err(WavError::InvalidHeader);
    }
    let riff_end = 8usize
        .checked_add(u32_le(&content[4..]) as usize)
        .ok_or(WavError::Truncated)?;
    let bytes = &content[..content.len().min(riff_end)];
    if bytes.len() < 12 {
        return Err(WavError::InvalidHeader);
    }
    let mut position = 12usize;
    let mut selected: Option<Format> = None;
    while let Some(header_end) = position.checked_add(8).filter(|end| *end <= bytes.len()) {
        let header = &bytes[position..header_end];
        let size = u32_le(&header[4..]) as usize;
        if &header[..4] == b"data" {
            let format = selected.ok_or(WavError::DataBeforeFormat)?;
            // Wave accepts repeated format chunks; validate only the final
            // format's conversion/rate limits after selecting the data.
            if !matches!(format.channels, 1 | 2) {
                return Err(WavError::InvalidChannels);
            }
            if !matches!(format.width, 1..=4) {
                return Err(WavError::InvalidWidth);
            }
            if !(1..=192000).contains(&format.rate) {
                return Err(WavError::InvalidRate);
            }
            let frame = usize::from(format.channels) * format.width as usize;
            let frames_bytes = size / frame * frame;
            let data_end = header_end
                .checked_add(frames_bytes)
                .ok_or(WavError::Truncated)?;
            let raw = bytes.get(header_end..data_end).ok_or(WavError::Truncated)?;
            let pcm =
                convert_pcm(raw, format.width as u8, format.channels as u8).map_err(|error| {
                    match error {
                        PcmError::UnsupportedWidth => WavError::InvalidWidth,
                        PcmError::UnsupportedChannels => WavError::InvalidChannels,
                        PcmError::InvalidSamples => WavError::InvalidSamples,
                    }
                })?;
            return Ok((pcm, format.rate));
        }
        let chunk_end = header_end.checked_add(size).ok_or(WavError::Truncated)?;
        let chunk = bytes
            .get(header_end..chunk_end)
            .ok_or(WavError::Truncated)?;
        if &header[..4] == b"fmt " {
            selected = Some(format(chunk)?);
        }
        position = chunk_end.checked_add(size % 2).ok_or(WavError::Truncated)?;
        if position > bytes.len() {
            return Err(WavError::Truncated);
        }
    }
    Err(WavError::MissingFormatOrData)
}

#[cfg(test)]
#[path = "voice_speech_wav_tests.rs"]
mod tests;
