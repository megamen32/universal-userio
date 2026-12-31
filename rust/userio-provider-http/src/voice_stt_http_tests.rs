use super::*;
struct FixtureRunner { requests: Vec<(String,String,String,Vec<u8>,Duration,bool)>, status:u16 }
impl Runner for FixtureRunner {
    fn post(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError> {
        self.requests.push((req.url.into(),req.key.into(),req.content_type,req.body,req.timeout,req.trust.is_https()));
        Ok(SttResponse { status:self.status, body: br#"{"text":"fixture","served_model":"small-fixture"}"#.to_vec() })
    }
}
const BOUNDARY:&str="agentcall-0123456789abcdef0123456789abcdef";
#[test]
fn actual_fixed_multipart_route_and_timeout_once() {
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    let url="http://fixture.invalid:7653/v1/audio/transcriptions?fixture=1";
    let wav=b"RIFFfixtureWAVE";
    let result=post_with(url,"fixture-key","fixture-model","ru",BOUNDARY,wav,12.5,None,&mut runner).unwrap();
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
        assert!(post_with(url,"key","model","ru",BOUNDARY,b"wav",1.,None,&mut runner).is_err());
    }
    assert!(post_with("http://fixture.invalid/transcribe","a\r\nb","model","ru",BOUNDARY,b"wav",1.,None,&mut runner).is_err());
    assert!(post_with("http://fixture.invalid/transcribe","key","model","ru","bad",b"wav",1.,None,&mut runner).is_err());
    assert!(post_with("http://fixture.invalid/transcribe","key","model","ru",BOUNDARY,b"wav",0.,None,&mut runner).is_err());
    assert!(runner.requests.is_empty());
    assert_eq!(post_with("http://fixture.invalid/transcribe","key","model","ru",BOUNDARY,b"wav",1.,None,&mut runner).unwrap().status,429);
    assert_eq!(runner.requests.len(),1);
}


struct StreamFixtureRunner { requests:Vec<(String,String,Vec<u8>,Duration,bool)>, response:Vec<u8> }
impl StreamRunner for StreamFixtureRunner {
    fn open(&mut self,req:FixedRequest<'_>)->Result<SttStreamResponse,SttHttpError> {
        self.requests.push((req.url.into(),req.key.into(),req.body,req.timeout,req.trust.is_https()));
        Ok(SttStreamResponse { status:200, stream:Some(TranscriptStream::new(Box::new(io::Cursor::new(self.response.clone())))) })
    }
}
#[test]
fn stream_multipart_and_incremental_data_events() {
    let source=b":comment\r\ndata: {\"type\":\"transcript.text.delta\",\r\ndata:  \"delta\":\"first \"}\r\n\r\ndata: {\"type\":\"transcript.text.done\",\"text\":\"first second\"}\n\n";
    let mut runner=StreamFixtureRunner{requests:vec![],response:source.to_vec()};
    let mut response=open_with("http://fixture.invalid/transcribe","key","model","ru",BOUNDARY,b"wav",3.5,None,&mut runner).unwrap();
    assert_eq!(runner.requests.len(),1);
    let req=&runner.requests[0];
    assert_eq!((&req.0[..],&req.1[..],req.3),("http://fixture.invalid/transcribe","key",Duration::from_secs_f64(3.5)));
    let body=String::from_utf8_lossy(&req.2);
    assert!(body.contains("name=\"model\"\r\n\r\nmodel\r\n"));
    assert!(body.contains("name=\"stream\"\r\n\r\ntrue\r\n"));
    assert!(body.find("name=\"model\"").unwrap()<body.find("name=\"stream\"").unwrap());
    assert!(body.find("name=\"stream\"").unwrap()<body.find("name=\"language\"").unwrap());
    let stream=response.stream.as_mut().unwrap();
    assert_eq!(stream.next_event().unwrap(),Some(TranscriptEvent::Delta("first ".into())));
    assert_eq!(stream.next_event().unwrap(),Some(TranscriptEvent::Done("first second".into())));
    assert_eq!(stream.next_event().unwrap(),None);
}
#[test]
fn incomplete_malformed_bounded_and_close_do_not_continue() {
    for source in [b"data: {\"type\":\"transcript.text.done\",\"text\":\"x\"}\n".as_slice(),
                   b"data: {\"type\":\"bad\"}\n\n".as_slice()] {
        let mut stream=TranscriptStream::new(Box::new(io::Cursor::new(source.to_vec())));
        assert!(stream.next_event().is_err());
        assert_eq!(stream.next_event().unwrap(),None);
    }
    let mut stream=TranscriptStream::new(Box::new(io::Cursor::new(vec![b'x';MAX_EVENT+1])));
    assert_eq!(stream.next_event(),Err(SttHttpError::ResponseLimit));
    assert_eq!(stream.next_event().unwrap(),None);
    let mut stream=TranscriptStream::new(Box::new(io::Cursor::new(b"ignored".to_vec())));
    stream.close();
    assert_eq!(stream.next_event().unwrap(),None);
}


#[cfg(feature="semantic-custom-ca")]
#[test]
fn configured_https_voice_context_is_roots_only_and_route_bound() {
    const CA:&[u8]=include_bytes!("../tests/fixtures/semantic_fictional_ca.pem");
    let trust=voice_trust("https://fixture.invalid/transcribe",Some(CA)).unwrap();
    assert!(trust.is_https());
    assert!(trust.accepts("https://fixture.invalid/transcribe"));
    assert!(!trust.accepts("http://fixture.invalid/transcribe"));
    let _builder=trust.apply(ureq::AgentBuilder::new());
    assert!(voice_trust("https://fixture.invalid/transcribe",None).is_err());
    assert!(voice_trust("https://fixture.invalid/transcribe",Some(b"invalid PEM")).is_err());
    assert!(voice_trust("http://fixture.invalid/transcribe",Some(CA)).is_err());
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    assert_eq!(post_with("https://fixture.invalid/transcribe","key","model","ru",BOUNDARY,b"wav",1.,Some(CA),&mut runner).unwrap().status,200);
    assert_eq!(runner.requests.len(),1);
    assert!(runner.requests[0].5);
    let mut stream_runner=StreamFixtureRunner { requests:vec![],response:b"data: {\"type\":\"transcript.text.done\",\"text\":\"fixture\"}\n\n".to_vec() };
    let mut response=open_with("https://fixture.invalid/transcribe","key","model","ru",BOUNDARY,b"wav",1.,Some(CA),&mut stream_runner).unwrap();
    assert_eq!(response.stream.as_mut().unwrap().next_event().unwrap(),Some(TranscriptEvent::Done("fixture".into())));
    assert_eq!(stream_runner.requests.len(),1);
    assert!(stream_runner.requests[0].4);
}


#[test]
fn only_actual_io_connection_reset_is_classified_as_retryable_raw_generation() {
    let reset=io::Error::new(io::ErrorKind::ConnectionReset,"fixture");
    assert_eq!(failure(&reset),SttHttpError::ConnectionReset);
    assert_eq!(request_failure(&reset),SttHttpError::Transport);
    assert_eq!(failure(&io::Error::new(io::ErrorKind::ConnectionAborted,"Unexpected EOF")),SttHttpError::Transport);
    assert_eq!(failure(&io::Error::new(io::ErrorKind::UnexpectedEof,"fixture")),SttHttpError::Transport);
}
