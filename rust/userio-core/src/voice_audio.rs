//! Pure mono little-endian PCM16 operations shared by the voice transports.
//! The caller owns buffering, rates, state lifetime, and all I/O.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResampleState {
    pub phase: i32,
    // Preserve the historical AudioSocket resampler's 16.16 sample history.
    pub previous: i32,
    pub current: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioError {
    PartialSample,
    Rate,
    State,
    OutputSize,
}

fn samples(pcm: &[u8]) -> Result<impl Iterator<Item = i16> + '_, AudioError> {
    let chunks = pcm.chunks_exact(2);
    if !chunks.remainder().is_empty() {
        return Err(AudioError::PartialSample);
    }
    Ok(chunks.map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]])))
}

fn gcd(mut a: i32, mut b: i32) -> i32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Rate conversion with linear interpolation and no synthetic tail on EOF.
/// Each call consumes all whole samples; pass its state to the next packet
/// of the same stream and reset the state when the rates change.
pub fn resample_pcm16(
    pcm: &[u8],
    source_rate: i32,
    target_rate: i32,
    state: Option<ResampleState>,
) -> Result<(Vec<u8>, ResampleState), AudioError> {
    let mut input = samples(pcm)?;
    if !(1..=192_000).contains(&source_rate) || !(1..=192_000).contains(&target_rate) {
        return Err(AudioError::Rate);
    }
    let factor = gcd(source_rate, target_rate);
    let source = source_rate / factor;
    let target = target_rate / factor;
    let mut state = state.unwrap_or(ResampleState {
        phase: -target,
        previous: 0,
        current: 0,
    });
    if !(-source.max(target)..0).contains(&state.phase) {
        return Err(AudioError::State);
    }
    let count = pcm.len() as i128 / 2;
    let steps = i128::from(state.phase) + count * i128::from(target);
    let frames = if steps < 0 { 0 } else { steps / i128::from(source) + 1 };
    let mut output = Vec::new();
    output
        .try_reserve_exact(usize::try_from(frames * 2).map_err(|_| AudioError::OutputSize)?)
        .map_err(|_| AudioError::OutputSize)?;
    loop {
        while state.phase < 0 {
            let Some(sample) = input.next() else {
                return Ok((output, state));
            };
            state.previous = state.current;
            state.current = i32::from(sample) << 16;
            state.phase += target;
        }
        let scaled = (i64::from(state.previous) * i64::from(state.phase)
            + i64::from(state.current) * i64::from(target - state.phase))
            / i64::from(target);
        output.extend_from_slice(&((scaled >> 16) as i16).to_le_bytes());
        state.phase -= source;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PcmLevels {
    pub rms: u32,
    pub peak: u32,
    pub digital_silence: bool,
}

/// Compute integer PCM levels and the existing one-quantum/DC silence test.
pub fn pcm16_levels(pcm: &[u8]) -> Result<PcmLevels, AudioError> {
    let mut sum = 0i64;
    let mut squares = 0.0;
    let mut min = 0;
    let mut max = 0;
    for (i, sample) in samples(pcm)?.enumerate() {
        let v = i32::from(sample);
        if i == 0 {
            min = v;
            max = v;
        } else {
            min = min.min(v);
            max = max.max(v);
        }
        sum += i64::from(v);
        squares += f64::from(v * v);
    }
    let count = (pcm.len() / 2).max(1);
    let avg = sum.div_euclid(count as i64) as i32;
    let mut digital_silence = max - avg <= 1 && avg - min <= 1;
    // The legacy bias wraps signed PCM16. An opposite-rail sample can
    // wrap to one quantum when the mean is exactly at one rail.
    if !digital_silence && (max - avg == 65_535 || avg - min == 65_535) {
        digital_silence = samples(pcm)?.all(|sample| {
            let centered = (i32::from(sample) - avg) as i16;
            (-1..=1).contains(&centered)
        });
    }
    Ok(PcmLevels {
        rms: (squares / count as f64).sqrt() as u32,
        peak: min.unsigned_abs().max(max.unsigned_abs()),
        digital_silence,
    })
}
