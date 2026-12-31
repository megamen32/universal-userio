use crate::archive_recording_packet_core::{split, PacketError};

fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut result = vec![kind];
    result.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    result.extend_from_slice(payload);
    result
}

#[test]
fn accepts_all_audio_kinds_and_ignores_non_audio() {
    let mut bytes = frame(0x01, b"header");
    let payloads: Vec<_> = (0x10..=0x16).map(|k| vec![k; k as usize]).collect();
    for (i, payload) in payloads.iter().enumerate() {
        bytes.extend(frame(0x10 + i as u8, payload));
    }
    bytes.extend(frame(0x17, b"ignore"));
    bytes.extend(frame(0x10, b""));
    let (tail, received) = split(&[], &bytes).unwrap();
    assert!(tail.is_empty());
    assert_eq!(received, [payloads, vec![vec![]]].concat());
}

#[test]
fn arbitrary_split_and_multiple_complete_packets() {
    let first = frame(0x10, b"ab");
    let second = frame(0x16, b"cd");
    let ignored = frame(3, b"ignored");
    let bytes = [first, ignored, second].concat();
    for boundary in 0..=bytes.len() {
        let (tail, mut received) = split(&[], &bytes[..boundary]).unwrap();
        let (tail, later) = split(&tail, &bytes[boundary..]).unwrap();
        received.extend(later);
        assert!(tail.is_empty());
        assert_eq!(received, [b"ab".to_vec(), b"cd".to_vec()]);
    }
}

#[test]
fn largest_fragment_stays_bounded_and_invalid_retained_state_refuses() {
    let payload = vec![7; u16::MAX as usize];
    let bytes = frame(0x16, &payload);
    let (tail, packets) = split(&[], &bytes[..bytes.len() - 1]).unwrap();
    assert_eq!(tail.len(), 65537);
    assert!(packets.is_empty());
    assert_eq!(
        split(&tail, &bytes[bytes.len() - 1..]).unwrap(),
        (vec![], vec![payload])
    );
    assert_eq!(split(&bytes, b""), Err(PacketError::InvalidRetainedState));
}
