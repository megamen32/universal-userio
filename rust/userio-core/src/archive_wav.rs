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
    if channels != 1 || width != 2 || !RATES.contains(&rate)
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
    let Some(pcm_bytes) = frames.checked_mul(2).filter(|bytes| bytes.checked_add(HEADER).is_some())
    else {
        return Some(invalid);
    };
    // The adapter compares this to the *observed* file size, not an earlier
    // stat. Do not turn this pure receipt into filesystem evidence.
    Some(json!({"valid":true,"frames":frames,"pcm_bytes":pcm_bytes}))
}
