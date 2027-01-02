use super::*;
#[test]
fn readiness_cache_owns_exact_pcm_and_metadata() {
    let mut cache = FixedSpeechCache::default();
    assert!(!cache.contains("one"));
    cache.put("one".into(), vec![1,0,2,0],12000,Some(1.2)).unwrap();
    assert_eq!(cache.get("one").unwrap().pcm, vec![1,0,2,0]);
    assert_eq!(cache.get("one").unwrap().rate,12000);
    assert_eq!(cache.get("one").unwrap().speed,Some(1.2));
    cache.put("one".into(),vec![3,0],16000,None).unwrap();
    assert_eq!(cache.len(),1);
    assert_eq!(cache.get("one").unwrap().speed,None);
    assert!(cache.remove("one"));
    assert!(!cache.remove("one"));
}
#[test]
fn invalid_metadata_never_replaces_ready_asset() {
    let mut cache = FixedSpeechCache::default();
    cache.put("one".into(),vec![1,0],192000,None).unwrap();
    assert!(cache.put("one".into(),vec![2,0],192000,Some(1.0)).is_err());
    assert!(cache.put("one".into(),vec![3,0],0,None).is_err());
    assert_eq!(cache.get("one").unwrap().pcm,vec![1,0]);
    assert_eq!(cache.len(),1);
}
