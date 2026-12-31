use super::*;

fn pcm(values: &[i16]) -> Vec<u8> {
    values.iter().flat_map(|x| x.to_le_bytes()).collect()
}

#[test]
fn signed_width_and_stereo_floor_match_actual_audioop_fixtures() {
    assert_eq!(
        convert_pcm(&[128, 255, 0, 127], 1, 1).unwrap(),
        pcm(&[-32768, -256, 0, 32512])
    );
    let width3 = [0, 0, 128, 255, 255, 255, 0, 1, 0, 255, 255, 127];
    assert_eq!(
        convert_pcm(&width3, 3, 1).unwrap(),
        pcm(&[-32768, -1, 1, 32767])
    );
    let width4 = [
        0, 0, 0, 128, 255, 255, 255, 255, 0, 0, 1, 0, 255, 255, 255, 127,
    ];
    assert_eq!(
        convert_pcm(&width4, 4, 1).unwrap(),
        pcm(&[-32768, -1, 1, 32767])
    );
    let stereo = pcm(&[-1, 0, 1, 0, 32767, -32768, 32767, 32767, -32768, -32768]);
    assert_eq!(
        convert_pcm(&stereo, 2, 2).unwrap(),
        pcm(&[-1, 0, -1, 32767, -32768])
    );
    assert_eq!(convert_pcm(&pcm(&[-7, 19]), 2, 1).unwrap(), pcm(&[-7, 19]));
}

#[test]
fn invalid_pcm_and_actual_threshold_boundaries() {
    assert_eq!(convert_pcm(&[1], 2, 1), Err(PcmError::InvalidSamples));
    assert_eq!(convert_pcm(&[1, 2], 2, 2), Err(PcmError::InvalidSamples));
    assert_eq!(convert_pcm(&[1, 2], 5, 1), Err(PcmError::UnsupportedWidth));
    assert_eq!(
        convert_pcm(&[1, 2], 1, 3),
        Err(PcmError::UnsupportedChannels)
    );
    let good = pcm(&vec![200; 1600]);
    assert_eq!(quality(good.len(), &good, 1), (Quality::Ready, 3200));
    assert_eq!(quality(3198, &good[..3198], 1), (Quality::Stub, 3200));
    let below_peak = pcm(&vec![199; 1600]);
    assert_eq!(
        quality(below_peak.len(), &below_peak, 1),
        (Quality::SilentOrInvalid, 3200)
    );
    let mut below_rms = vec![0; 1600];
    below_rms[0] = 200;
    assert_eq!(
        quality(3200, &pcm(&below_rms), 1),
        (Quality::SilentOrInvalid, 3200)
    );
    assert_eq!(
        quality(good.len() + 1, &good, 1),
        (Quality::SilentOrInvalid, 3200)
    );
    assert_eq!(quality(good.len(), &good, 0), (Quality::Stub, 30000));
    let max = pcm(&vec![200; 480000]);
    assert_eq!(quality(max.len(), &max, 100000), (Quality::Ready, 60000));
    let over = pcm(&vec![200; 480001]);
    assert_eq!(quality(over.len(), &over, 1), (Quality::Capacity, 3200));
}
