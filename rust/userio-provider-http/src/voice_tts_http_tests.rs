use super::*;
struct FixtureRunner { requests:Vec<(String,String,String,Vec<u8>,Duration,bool)>,status:u16 }
impl TtsRunner for FixtureRunner {
    fn request(&mut self,req:FixedRequest<'_>,_limit:usize)->Result<SttResponse,SttHttpError> {
        self.requests.push((req.url.into(),req.key.into(),req.content_type,req.body,req.timeout,req.trust.is_https()));
        Ok(SttResponse { status:self.status,body:b"RIFFfixtureWAVE".to_vec() })
    }
}
#[test]
fn exact_qwen_warm_form_route_no_auth_and_timeout() {
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    let url="http://fixture.invalid:30802/synthesize?fixture=1";
    let result=post_with(url,"Fixture + ~ * & Я","qwen ~ * +",9.25,None,&mut runner).unwrap();
    assert_eq!(result.status,200);
    assert_eq!(result.body,b"RIFFfixtureWAVE");
    assert_eq!(runner.requests.len(),1);
    let req=&runner.requests[0];
    assert_eq!((&req.0[..],&req.1[..],&req.2[..],req.4),
               (url,"","application/x-www-form-urlencoded",Duration::from_secs_f64(9.25)));
    assert_eq!(req.3,b"text=Fixture+%2B+~+%2A+%26+%D0%AF&language=Russian&engine=qwen+~+%2A+%2B");
}
#[test]
fn unproven_route_and_timeout_never_dispatch_status_once() {
    let mut runner=FixtureRunner { requests:vec![],status:503 };
    for url in ["https://fixture.invalid/synthesize","http://user@fixture.invalid/synthesize",
                "http://fixture.invalid/../synthesize","http://fixture.invalid/synthesize#fragment"] {
        assert!(post_with(url,"x","engine",1.,None,&mut runner).is_err());
    }
    assert!(post_with("http://fixture.invalid/synthesize","x","engine",0.,None,&mut runner).is_err());
    assert!(runner.requests.is_empty());
    assert_eq!(post_with("http://fixture.invalid/synthesize","x","engine",1.,None,&mut runner).unwrap().status,503);
    assert_eq!(runner.requests.len(),1);
}


#[test]
fn same_fixed_form_handles_existing_silero_engine() {
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    let url="http://fixture.invalid:30802/synthesize?silero=1";
    assert_eq!(post_with(url,"fixture","silero",10.,None,&mut runner).unwrap().status,200);
    assert_eq!(runner.requests.len(),1);
    let req=&runner.requests[0];
    assert_eq!((&req.0[..],&req.1[..],req.4),(url,"",Duration::from_secs(10)));
    assert_eq!(req.3,b"text=fixture&language=Russian&engine=silero");
}


struct SiteRunner {
    requests:Vec<(VoiceMethod,String,String,Option<String>,String,Vec<u8>,Duration,usize,bool)>,
    responses:std::collections::VecDeque<SttResponse>,
}
impl TtsRunner for SiteRunner {
    fn request(&mut self,req:FixedRequest<'_>,limit:usize)->Result<SttResponse,SttHttpError> {
        self.requests.push((req.method,req.url.into(),req.key.into(),req.uid.map(str::to_owned),
            req.content_type,req.body,req.timeout,limit,req.trust.is_https()));
        self.responses.pop_front().ok_or(SttHttpError::Transport)
    }
}
fn site_runner(status:u16,body:&[u8])->SiteRunner {
    SiteRunner { requests:vec![],responses:std::collections::VecDeque::from([
        SttResponse { status,body:body.to_vec() },
        SttResponse { status:200,body:b"RIFFfixtureWAVE".to_vec() },
    ]) }
}
#[test]
fn qwen_site_exact_post_and_same_origin_get_uid_and_timeout() {
    let mut runner=site_runner(200,br#"{"audio_url":"/assets/fixture.wav?token=fixture"}"#);
    let response=site_with("http://fixture.invalid:30802/site/","Fixture + Я","qwen","fixture-uid",9.25,None,&mut runner).unwrap();
    assert_eq!(response.body,b"RIFFfixtureWAVE");
    assert_eq!(runner.requests.len(),2);
    let first=&runner.requests[0];let second=&runner.requests[1];
    assert_eq!(first.0,VoiceMethod::Post);
    assert_eq!(first.1,"http://fixture.invalid:30802/site/api/speak");
    assert_eq!(first.2,"");assert_eq!(first.3.as_deref(),Some("fixture-uid"));
    assert_eq!(first.4,"application/x-www-form-urlencoded");
    assert_eq!(first.5,b"text=Fixture+%2B+%D0%AF&language=Russian&engine=qwen");
    assert_eq!(first.6,Duration::from_secs_f64(9.25));
    assert_eq!(first.7,MAX_SITE_JSON);
    assert_eq!(second.0,VoiceMethod::Get);
    assert_eq!(second.1,"http://fixture.invalid:30802/site/assets/fixture.wav?token=fixture");
    assert_eq!(second.2,"");assert_eq!(second.3.as_deref(),Some("fixture-uid"));
    assert_eq!(second.4,"");assert!(second.5.is_empty());
    assert_eq!(second.6,first.6);assert_eq!(second.7,MAX_WAV_RESPONSE);
}
#[test]
fn qwen_site_invalid_asset_and_status_never_issue_second_request() {
    for suffix in ["https://foreign.invalid/a","//foreign.invalid/a","@foreign.invalid/a",
                   "/../a","/%2e%2e/a","/a#fragment","/a\\foreign","asset.wav"] {
        let body=serde_json::json!({"audio_url":suffix}).to_string();
        let mut runner=site_runner(200,body.as_bytes());
        assert!(site_with("http://fixture.invalid/site","x","qwen","uid",1.,None,&mut runner).is_err());
        assert_eq!(runner.requests.len(),1);
    }
    for body in [br#"{"audio_url":null}"#.as_slice(),b"malformed".as_slice()] {
        let mut runner=site_runner(200,body);
        assert!(site_with("http://fixture.invalid/site","x","qwen","uid",1.,None,&mut runner).is_err());
        assert_eq!(runner.requests.len(),1);
    }
    let mut runner=site_runner(503,b"");
    assert_eq!(site_with("http://fixture.invalid/site","x","qwen","uid",1.,None,&mut runner).unwrap().status,503);
    assert_eq!(runner.requests.len(),1);
    let mut runner=site_runner(200,br#"{"audio_url":"/asset.wav"}"#);
    runner.responses.back_mut().unwrap().status=503;
    assert_eq!(site_with("http://fixture.invalid/site","x","qwen","uid",1.,None,&mut runner).unwrap().status,503);
    assert_eq!(runner.requests.len(),2);
    let mut runner=site_runner(200,br#"{"audio_url":"/asset.wav"}"#);
    assert!(site_with("https://fixture.invalid/site","x","qwen","uid",1.,None,&mut runner).is_err());
    assert!(site_with("http://fixture.invalid/site","x","qwen","uid\r\n",1.,None,&mut runner).is_err());
    assert!(runner.requests.is_empty());
}


#[cfg(feature="semantic-custom-ca")]
#[test]
fn configured_https_warm_and_qwen_site_share_exact_selected_trust() {
    const CA:&[u8]=include_bytes!("../tests/fixtures/semantic_fictional_ca.pem");
    let mut warm=FixtureRunner { requests:vec![],status:200 };
    assert_eq!(post_with("https://fixture.invalid/synthesize","fixture","silero",10.,Some(CA),&mut warm).unwrap().status,200);
    assert_eq!(warm.requests.len(),1);
    assert!(warm.requests[0].5);
    let mut site=site_runner(200,br#"{"audio_url":"/asset.wav"}"#);
    assert_eq!(site_with("https://fixture.invalid/site","fixture","qwen","fixture-uid",1.,Some(CA),&mut site).unwrap().status,200);
    assert_eq!(site.requests.len(),2);
    assert_eq!(site.requests[0].1,"https://fixture.invalid/site/api/speak");
    assert_eq!(site.requests[1].1,"https://fixture.invalid/site/asset.wav");
    assert!(site.requests.iter().all(|request|request.8));
}


#[test]
fn minimax_actual_fixed_json_bearer_and_timeout_once() {
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    let url="http://fixture.invalid/minimax";
    assert_eq!(minimax_with(url,"fixture-key","fixture-model","fixture-voice","Fixture Я",11.5,None,&mut runner).unwrap().status,200);
    assert_eq!(runner.requests.len(),1);
    let req=&runner.requests[0];
    assert_eq!((&req.0[..],&req.1[..],&req.2[..],req.4),
               (url,"fixture-key","application/json",Duration::from_secs_f64(11.5)));
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&req.3).unwrap(),serde_json::json!({
        "model":"fixture-model","text":"Fixture Я","stream":false,"language_boost":"Russian","output_format":"hex",
        "voice_setting":{"voice_id":"fixture-voice","speed":1.0,"vol":1.0,"pitch":0},
        "audio_setting":{"sample_rate":8000,"bitrate":128000,"format":"wav","channel":1}
    }));
    assert!(!req.5);
}
#[test]
fn minimax_refusal_and_unproven_route_never_replay() {
    let mut runner=FixtureRunner { requests:vec![],status:429 };
    assert!(minimax_with("https://fixture.invalid/minimax","key","model","voice","fixture",1.,None,&mut runner).is_err());
    assert!(minimax_with("http://fixture.invalid/minimax","bad\r\nkey","model","voice","fixture",1.,None,&mut runner).is_err());
    assert!(runner.requests.is_empty());
    assert_eq!(minimax_with("http://fixture.invalid/minimax","key","model","voice","fixture",1.,None,&mut runner).unwrap().status,429);
    assert_eq!(runner.requests.len(),1);
}
#[cfg(feature="semantic-custom-ca")]
#[test]
fn minimax_proven_https_uses_same_pinned_configured_trust() {
    const CA:&[u8]=include_bytes!("../tests/fixtures/semantic_fictional_ca.pem");
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    assert_eq!(minimax_with("https://fixture.invalid/minimax","key","model","voice","fixture",1.,Some(CA),&mut runner).unwrap().status,200);
    assert_eq!(runner.requests.len(),1);
    assert!(runner.requests[0].5);
}
