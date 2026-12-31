use super::*;
struct FixtureRunner { requests:Vec<(String,String,String,Vec<u8>,Duration)>,status:u16 }
impl WarmRunner for FixtureRunner {
    fn post(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError> {
        self.requests.push((req.url.into(),req.key.into(),req.content_type,req.body,req.timeout));
        Ok(SttResponse { status:self.status,body:b"RIFFfixtureWAVE".to_vec() })
    }
}
#[test]
fn exact_qwen_warm_form_route_no_auth_and_timeout() {
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    let url="http://fixture.invalid:30802/synthesize?fixture=1";
    let result=post_with(url,"Fixture + ~ * & Я","qwen ~ * +",9.25,&mut runner).unwrap();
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
        assert!(post_with(url,"x","engine",1.,&mut runner).is_err());
    }
    assert!(post_with("http://fixture.invalid/synthesize","x","engine",0.,&mut runner).is_err());
    assert!(runner.requests.is_empty());
    assert_eq!(post_with("http://fixture.invalid/synthesize","x","engine",1.,&mut runner).unwrap().status,503);
    assert_eq!(runner.requests.len(),1);
}


#[test]
fn same_fixed_form_handles_existing_silero_engine() {
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    let url="http://fixture.invalid:30802/synthesize?silero=1";
    assert_eq!(post_with(url,"fixture","silero",10.,&mut runner).unwrap().status,200);
    assert_eq!(runner.requests.len(),1);
    let req=&runner.requests[0];
    assert_eq!((&req.0[..],&req.1[..],req.4),(url,"",Duration::from_secs(10)));
    assert_eq!(req.3,b"text=fixture&language=Russian&engine=silero");
}
