//! Mono PCM16 streaming rate conversion compatible with the legacy audioop state.
pub type RateState = (i32, ((i32, i32),));
const MAX_OUTPUT: usize = 64 * 1024 * 1024;

fn gcd(mut a: i32, mut b: i32) -> i32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

pub fn resample(
    input: &[u8], source: i32, target: i32, state: Option<RateState>,
) -> Result<(Vec<u8>, RateState), &'static str> {
    if source <= 0 || target <= 0 || input.len() % 2 != 0 {
        return Err("invalid PCM samples or rates");
    }
    let divisor = gcd(source,target);
    let source = source / divisor;
    let target = target / divisor;
    let (phase, ((mut previous,mut current),)) = state.unwrap_or((-target,((0,0),)));
    if phase >= 0 {
        return Err("invalid PCM resampling state");
    }
    let total = i128::from(phase) + (input.len()/2) as i128 * i128::from(target);
    let samples = if total < 0 { 0 } else { total / i128::from(source) + 1 };
    if samples > (MAX_OUTPUT/2) as i128 {
        return Err("PCM resampling output exceeds limit");
    }
    let mut output = Vec::new();
    output.try_reserve_exact(samples as usize * 2).map_err(|_| "PCM resampling allocation failed")?;
    let mut phase = phase;
    let mut chunks = input.chunks_exact(2);
    loop {
        while phase < 0 {
            let Some(sample) = chunks.next() else {
                return Ok((output, (phase, ((previous,current),))));
            };
            previous = current;
            current = i32::from(i16::from_le_bytes([sample[0],sample[1]])) << 16;
            phase += target;
        }
        while phase >= 0 {
            let value = ((f64::from(previous) * f64::from(phase)
                + f64::from(current) * f64::from(target-phase)) / f64::from(target)) as i32;
            output.extend_from_slice(&((value >> 16) as i16).to_le_bytes());
            phase -= source;
        }
    }
}

#[cfg(test)]
#[path = "voice_resample_tests.rs"]
mod tests;
