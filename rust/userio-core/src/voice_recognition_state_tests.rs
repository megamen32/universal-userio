use super::*;
#[test]
fn uncertain_carry_times_and_evidence_sequences() {
    let mut state=RecognitionState::default();
    assert_eq!(state.append(&[1,2],Some(1.0)).unwrap(),&[1,2]);
    state.elapsed(0.25).unwrap();
    assert_eq!(state.separate(Some(2.5),0).unwrap(),None);
    assert_eq!(state.append(&[3,4],Some(1.1)).unwrap(),&[1,2,3,4]);
    state.elapsed(0.5).unwrap();
    assert_eq!(state.next_utterance().unwrap(),1);
    assert_eq!(state.take_recognized(),(Some(1.1),0.75,Some(1.0)));
    assert!(state.snapshot().is_empty());
    state.append(&[5,6],Some(3.0)).unwrap();
    assert_eq!(state.separate(Some(4.500001),0).unwrap(),Some(vec![5,6]));
    assert_eq!(state.next_evidence().unwrap(),0);
    assert_eq!(state.next_evidence().unwrap(),1);
    assert!(state.snapshot().is_empty());
}
#[test]
fn saturation_boundary_and_monotonic_sequences_survive_clear() {
    let mut state=RecognitionState::default();
    state.append(&vec![1;640000],None).unwrap();
    assert!(!state.saturated());
    state.append(&[2,0],None).unwrap();
    assert!(state.saturated());
    assert_eq!(state.next_utterance().unwrap(),1);
    state.clear();
    assert!(!state.saturated());
    assert_eq!(state.next_utterance().unwrap(),2);
    assert!(state.append(&[0],Some(f64::NAN)).is_err());
    assert!(state.elapsed(-1.).is_err());
}
