use super::*;
struct FixtureRunner { requests: Vec<(String,String,String,Vec<u8>,Duration)>, status:u16 }
impl Runner for FixtureRunner {
    fn post(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError> {
        self.requests.push((req.url.into(),req.key.into(),req.content_type,req.body,req.timeout));
        Ok(SttResponse { status:self.status, body: br#"{"text":"fixture","served_model":"small-fixture"}"#.to_vec() })
    }
}
const BOUNDARY:&str="agentcall-0123456789abcdef0123456789abcdef";
#[test]
fn actual_fixed_multipart_route_and_timeout_once() {
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    let url="http://fixture.invalid:7653/v1/audio/transcriptions?fixture=1";
    let wav=b"RIFFfixtureWAVE";
    let result=post_with(url,"fixture-key","fixture-model","ru",BOUNDARY,wav,12.5,&mut runner).unwrap();
    assert_eq!(result.status,200);
    assert_eq!(runner.requests.len(),1);
    let req=&runner.requests[0];
    assert_eq!((&req.0[..],&req.1[..],req.4),(url,"fixture-key",Duration::from_secs_f64(12.5)));
    assert_eq!(req.2,format!("multipart/form-data; boundary={BOUNDARY}"));
    let expected=format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nfixture-model\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\nru\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"response_format\"\r\n\r\njson\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"vad_filter\"\r\n\r\ntrue\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"cache\"\r\n\r\nfalse\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"call.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfixtureWAVE\r\n--{BOUNDARY}--\r\n");
    assert_eq!(req.3,expected.as_bytes());
}
#[test]
fn unproven_routes_and_invalid_request_never_dispatch() {
    let mut runner=FixtureRunner { requests:vec![],status:429 };
    for url in ["https://fixture.invalid/transcribe","http://user@fixture.invalid/transcribe",
                "http://fixture.invalid/a/../transcribe","http://fixture.invalid/transcribe#fragment"] {
        assert!(post_with(url,"key","model","ru",BOUNDARY,b"wav",1.,&mut runner).is_err());
    }
    assert!(post_with("http://fixture.invalid/transcribe","a\r\nb","model","ru",BOUNDARY,b"wav",1.,&mut runner).is_err());
    assert!(post_with("http://fixture.invalid/transcribe","key","model","ru","bad",b"wav",1.,&mut runner).is_err());
    assert!(post_with("http://fixture.invalid/transcribe","key","model","ru",BOUNDARY,b"wav",0.,&mut runner).is_err());
    assert!(runner.requests.is_empty());
    assert_eq!(post_with("http://fixture.invalid/transcribe","key","model","ru",BOUNDARY,b"wav",1.,&mut runner).unwrap().status,429);
    assert_eq!(runner.requests.len(),1);
}
