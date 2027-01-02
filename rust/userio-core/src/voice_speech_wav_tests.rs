use super::*;

fn chunk(id: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
    let mut result = id.to_vec();
    result.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    result.extend_from_slice(bytes);
    if bytes.len() % 2 != 0 {
        result.push(0);
    }
    result
}

fn riff(chunks: Vec<Vec<u8>>) -> Vec<u8> {
    let payload = [b"WAVE".to_vec(), chunks.concat()].concat();
    let mut result = b"RIFF".to_vec();
    result.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    result.extend_from_slice(&payload);
    result
}

fn fmt(tag: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
    let width = (bits + 7) / 8;
    [
        tag.to_le_bytes().as_slice(),
        channels.to_le_bytes().as_slice(),
        rate.to_le_bytes().as_slice(),
        (rate * u32::from(channels) * u32::from(width))
            .to_le_bytes()
            .as_slice(),
        (channels * width).to_le_bytes().as_slice(),
        bits.to_le_bytes().as_slice(),
    ]
    .concat()
}

fn pcm(values: &[i16]) -> Vec<u8> {
    values.iter().flat_map(|x| x.to_le_bytes()).collect()
}

#[test]
fn actual_python_wave_pcm_chunks_padding_width_and_rate() {
    // Python wave rounds 20 bits to three bytes, skips odd ancillary chunks,
    // and uses the first data chunk after fmt. Existing conversion preserves
    // audioop's signed high bits and stereo floor.
    let samples = [0, 0, 128, 255, 255, 255, 0, 1, 0, 255, 255, 127];
    let wav = riff(vec![
        chunk(b"JUNK", b"x"),
        chunk(b"fmt ", &fmt(1, 2, 12000, 20)),
        chunk(b"LIST", b"xy"),
        chunk(b"data", &samples),
        chunk(b"data", &pcm(&[1234])),
    ]);
    assert_eq!(decode_wave(&wav).unwrap(), (pcm(&[-16385, 16384]), 12000));

    let partial = riff(vec![
        chunk(b"fmt ", &fmt(1, 1, 8000, 16)),
        chunk(b"data", &[1, 2, 3]),
    ]);
    assert_eq!(decode_wave(&partial).unwrap(), (vec![1, 2], 8000));

    let mut no_final_pad = riff(vec![
        chunk(b"fmt ", &fmt(1, 1, 8000, 8)),
        chunk(b"data", &[128]),
    ]);
    no_final_pad.pop(); // Python accepts a missing pad after the final data byte.
    assert_eq!(decode_wave(&no_final_pad).unwrap(), (pcm(&[-32768]), 8000));
}

#[test]
fn python312_extensible_pcm_only_and_last_valid_format() {
    let mut extended = fmt(0xfffe, 1, 44100, 16);
    extended.extend_from_slice(&22u16.to_le_bytes());
    extended.extend_from_slice(&16u16.to_le_bytes());
    extended.extend_from_slice(&4u32.to_le_bytes());
    extended.extend_from_slice(&PCM_SUBTYPE);
    let wave = riff(vec![
        chunk(b"fmt ", &fmt(1, 3, 0, 40)),
        chunk(b"fmt ", &extended),
        chunk(b"data", &pcm(&[123, -456])),
    ]);
    assert_eq!(decode_wave(&wave).unwrap(), (pcm(&[123, -456]), 44100));
    extended[24] = 3; // IEEE float subtype is not PCM.
    let bad = riff(vec![chunk(b"fmt ", &extended), chunk(b"data", &[0, 0])]);
    assert_eq!(decode_wave(&bad), Err(WavError::UnsupportedFormat));
}

#[test]
fn invalid_or_truncated_source_refuses_without_scanning_outside_riff() {
    assert_eq!(decode_wave(b"not a waveform"), Err(WavError::InvalidHeader));
    let before_fmt = riff(vec![
        chunk(b"data", &[1, 2]),
        chunk(b"fmt ", &fmt(1, 1, 8000, 16)),
    ]);
    assert_eq!(decode_wave(&before_fmt), Err(WavError::DataBeforeFormat));
    let bad_rate = riff(vec![
        chunk(b"fmt ", &fmt(1, 1, 0, 16)),
        chunk(b"data", &[1, 2]),
    ]);
    assert_eq!(decode_wave(&bad_rate), Err(WavError::InvalidRate));
    let bad_channel = riff(vec![
        chunk(b"fmt ", &fmt(1, 3, 8000, 16)),
        chunk(b"data", &[0; 6]),
    ]);
    assert_eq!(decode_wave(&bad_channel), Err(WavError::InvalidChannels));
    let mut incomplete = riff(vec![
        chunk(b"fmt ", &fmt(1, 1, 8000, 16)),
        chunk(b"data", &[1, 2, 3, 4]),
    ]);
    incomplete.pop();
    assert_eq!(decode_wave(&incomplete), Err(WavError::Truncated));
    let mut outside_riff = riff(vec![
        chunk(b"fmt ", &fmt(1, 1, 8000, 16)),
        chunk(b"data", &[1, 2]),
    ]);
    outside_riff[4..8].copy_from_slice(&4u32.to_le_bytes());
    assert_eq!(
        decode_wave(&outside_riff),
        Err(WavError::MissingFormatOrData)
    );
    let mut huge = riff(vec![
        chunk(b"fmt ", &fmt(1, 1, 8000, 16)),
        chunk(b"JUNK", &[]),
    ]);
    huge[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(decode_wave(&huge), Err(WavError::Truncated));
}
