use super::*;
fn pcm(samples:&[i16])->Vec<u8>{ samples.iter().flat_map(|x|x.to_le_bytes()).collect() }
#[test]
fn streaming_and_rate_changes() {
    let (a,s)=resample(&pcm(&[-32768,-1,0,1,32767]),2,3,None).unwrap();
    assert_eq!(a,pcm(&[-32768,-10924,-1,0,0,10923,32767]));
    assert_eq!(s,(-2,((65536,2147418112),)));
    assert_eq!(resample(&[],2,3,Some(s)).unwrap(),(vec![],s));
    let (a,s)=resample(&pcm(&[12,-12]),2,3,Some(s)).unwrap();
    assert_eq!((a,s),(pcm(&[10930,4,-12]),(-2,((786432,-786432),))));
    assert_eq!(resample(&pcm(&[7,-7,4]),7,3,Some(s)).unwrap(),
               (pcm(&[0,4]),(-7,((-458752,262144),))));
}
#[test]
fn common_rates_exact() {
    let (a,s)=resample(&pcm(&[1,-1,2,-2]),44100,48000,None).unwrap();
    assert_eq!((a,s),(pcm(&[1,-1,1,-2]),(-108,((131072,-131072),))));
    assert_eq!(resample(&pcm(&[3,-3]),44100,48000,Some(s)).unwrap(),
               (pcm(&[1,-1]),(-82,((196608,-196608),))));
    let (a,s)=resample(&pcm(&[100,200,300,400,500]),48000,8000,None).unwrap();
    assert_eq!((a,s),(pcm(&[100]),(-2,((26214400,32768000),))));
    assert_eq!(resample(&pcm(&[600,700]),48000,8000,Some(s)).unwrap(),
               (pcm(&[700]),(-6,((39321600,45875200),))));
}
#[test]
fn malformed_and_unbounded_refuse() {
    assert!(resample(&[1],8000,48000,None).is_err());
    assert!(resample(&[],0,8000,None).is_err());
    assert!(resample(&[],8000,-1,None).is_err());
    assert!(resample(&[],8000,48000,Some((0,((0,0),)))).is_err());
    assert!(resample(&pcm(&[1,2]),1,i32::MAX,None).is_err());
}
