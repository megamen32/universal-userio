//! Pure WAV header metadata policy. The effect adapter owns file identity,
//! bounds before opening, decoding and the exact observed file-size check.
use crate::command::keys;
use serde_json::{json, Value};

const RATES: [u64; 7] = [8000, 12000, 16000, 24000, 32000, 44100, 48000];
const HEADER: u64 = 44;
const MAX_SECONDS: u64 = 7200;

pub(crate) fn evaluate(input: &Value) -> Option<Value> {
    if !keys(
        input,
        &[
            "initial_file_bytes",
            "channels",
            "sample_width",
            "sample_rate",
            "frames",
            "manifest_rate",
        ],
    ) {
        return None;
    }
    let size = input["initial_file_bytes"].as_u64()?;
    let channels = input["channels"].as_u64()?;
    let width = input["sample_width"].as_u64()?;
    let rate = input["sample_rate"].as_u64()?;
    let frames = input["frames"].as_u64()?;
    let expected = if input["manifest_rate"].is_null() {
        None
    } else {
        Some(input["manifest_rate"].as_u64()?)
    };
    let invalid = json!({"valid":false,"frames":0,"pcm_bytes":0});
    if channels != 1
        || width != 2
        || !RATES.contains(&rate)
        || expected.is_some_and(|expected| expected != rate)
    {
        return Some(invalid);
    }
    // Standalone accounting historically uses the global 48k cap; the
    // completed archive reader uses its manifest's exact sample-rate cap.
    let cap = HEADER + expected.unwrap_or(48000) * 2 * MAX_SECONDS;
    if !(HEADER..=cap).contains(&size) {
        return Some(invalid);
    }
    let Some(pcm_bytes) = frames
        .checked_mul(2)
        .filter(|bytes| bytes.checked_add(HEADER).is_some())
    else {
        return Some(invalid);
    };
    // The adapter compares this to the *observed* file size, not an earlier
    // stat. Do not turn this pure receipt into filesystem evidence.
    Some(json!({"valid":true,"frames":frames,"pcm_bytes":pcm_bytes}))
}

/// Decode the canonical 44-byte mono PCM16 WAV emitted by
/// voice/agentcall_recording.py CallRecorder, including closed partial tracks.
/// Archive ingress and handover copy these bytes without transcoding. The
/// legacy reader's exact 44 + frames*2 extent already excludes well-formed
/// additional RIFF chunks. Misdeclared RIFF/data size, byte rate and block
/// alignment now refuse; explicit legacy Python rollback is separate.
/// The caller owns an already selected fd and verifies unchanged file extent.
pub(crate) fn decode_header(input: &Value) -> Option<Value> {
    if !keys(input, &["header", "initial_file_bytes", "manifest_rate"]) {
        return None;
    }
    let size = input["initial_file_bytes"].as_u64()?;
    let expected = if input["manifest_rate"].is_null() {
        None
    } else {
        Some(input["manifest_rate"].as_u64()?)
    };
    let invalid = json!({"valid":false,"frames":0,"pcm_bytes":0});
    let Some(raw) = input["header"].as_array() else {
        return Some(invalid);
    };
    if raw.len() != 44
        || !(HEADER..=HEADER + expected.unwrap_or(48000).min(48000) * 2 * MAX_SECONDS)
            .contains(&size)
    {
        return Some(invalid);
    }
    let mut header = [0u8; 44];
    for (out, value) in header.iter_mut().zip(raw) {
        let Some(byte) = value.as_u64().and_then(|n| u8::try_from(n).ok()) else {
            return Some(invalid);
        };
        *out = byte;
    }
    let u16le = |offset: usize| u16::from_le_bytes(header[offset..offset + 2].try_into().unwrap());
    let u32le =
        |offset: usize| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap()) as u64;
    let rate = u32le(24);
    let pcm_bytes = u32le(40);
    if &header[..4] != b"RIFF"
        || &header[8..16] != b"WAVEfmt "
        || &header[36..40] != b"data"
        || u32le(4) + 8 != size
        || u32le(16) != 16
        || u16le(20) != 1
        || u16le(22) != 1
        || u16le(32) != 2
        || u16le(34) != 16
        || !RATES.contains(&rate)
        || expected.is_some_and(|expected| expected != rate)
        || u32le(28) != rate * 2
        || pcm_bytes % 2 != 0
        || HEADER + pcm_bytes != size
    {
        return Some(invalid);
    }
    Some(json!({"valid":true,"frames":pcm_bytes/2,"pcm_bytes":pcm_bytes}))
}
