use super::*;
fn pcm(samples:&[i16])->Vec<u8>{samples.iter().flat_map(|x|x.to_le_bytes()).collect()}
#[test]
fn independent_states_and_private_redaction() {
    let mut media=IncomingMedia::default();
    assert_eq!(IncomingMedia::classify(0),Some(0));
    assert_eq!(IncomingMedia::classify(5),None);
    assert_eq!(IncomingMedia::classify(0x16),Some(48000));
    let input=pcm(&[100,200,300,400,500]);
    let (clean,code)=IncomingMedia::redact(&input,48000,false).unwrap();
    assert_eq!((clean,code),(input.clone(),None));
    assert_eq!(media.recognition(&input,48000).unwrap(),pcm(&[100]));
    assert_eq!(media.archive(&input,48000,16000).unwrap(),pcm(&[100,400]));
    let private=pcm(&[600,700]);
    let (clean,code)=IncomingMedia::redact(&private,48000,true).unwrap();
    assert_eq!(clean,vec![0;4]);
    assert_eq!(code,Some(pcm(&[600])));
    assert_eq!(media.recognition(&clean,48000).unwrap(),pcm(&[0]));
    assert_eq!(media.archive(&clean,48000,16000).unwrap(),pcm(&[0]));
    assert_eq!(IncomingMedia::partial(&[1,2,3],true),vec![0,0]);
    assert_eq!(IncomingMedia::partial(&[1,2,3],false),vec![1,2]);
}
