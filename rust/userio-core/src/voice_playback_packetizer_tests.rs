use super::*;
#[test]
fn exact_stream_packets_across_fragmented_chunks_and_finish() {
    for (rate,kind,size) in [(8000,0x10,320),(48000,0x16,1920)] {
        let mut p = PlaybackPacketizer::new(rate).unwrap();
        p.push(&vec![1;size/2]).unwrap();
        assert!(p.next_packet().is_none());
        p.push(&vec![2;size]).unwrap();
        let packet = p.next_packet().unwrap();
        assert_eq!(&packet[..3], &[kind,(size>>8) as u8,size as u8]);
        assert_eq!(&packet[3..3+size/2],&vec![1;size/2]);
        assert_eq!(&packet[3+size/2..],&vec![2;size/2]);
        assert!(p.next_packet().is_none());
        p.push(&[3,4]).unwrap();
        let tail = p.finish_packet().unwrap().unwrap();
        assert_eq!(&tail[3..3+size/2],&vec![2;size/2]);
        assert_eq!(&tail[3+size/2..5+size/2],&[3,4]);
        assert!(tail[5+size/2..].iter().all(|byte|*byte==0));
        assert!(p.finish_packet().unwrap().is_none());
        assert!(p.push(&[1,2]).is_err());
    }
}
#[test]
fn invalid_rate_and_premature_finish_refuse() {
    assert!(PlaybackPacketizer::new(22050).is_err());
    let mut p=PlaybackPacketizer::new(8000).unwrap();
    p.push(&[0;320]).unwrap();
    assert!(p.finish_packet().is_err());
    assert!(p.next_packet().is_some());
    assert!(p.finish_packet().unwrap().is_none());
}
