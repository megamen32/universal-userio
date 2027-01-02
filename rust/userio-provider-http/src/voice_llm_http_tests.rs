use super::*;
struct FixtureRunner { requests:Vec<(String,String,Vec<u8>,Duration,bool)>,status:u16 }
impl LlmRunner for FixtureRunner {
    fn request(&mut self,req:FixedRequest<'_>)->Result<SttResponse,SttHttpError> {
        self.requests.push((req.url.into(),req.key.into(),req.body,req.timeout,req.trust.is_https()));
        Ok(SttResponse { status:self.status,body:b"{}".to_vec() })
    }
}
#[test]
fn actual_reply_modes_exact_json_and_warm_no_auth() {
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    let history=vec![("system".into(),"fixture system".into()),("user".into(),"fixture user".into())];
    let url="http://fixture.invalid/api/chat";
    for mode in ["ollama","openai-compatible","glm-fallback"] {
        assert_eq!(reply_with(url,"key",mode,"model",&history,321,"high",7.25,None,&mut runner).unwrap().status,200);
    }
    warm_with("http://fixture.invalid/api/generate","model",7.25,None,&mut runner).unwrap();
    assert_eq!(runner.requests.len(),4);
    let payloads=runner.requests.iter().map(|req|serde_json::from_slice::<serde_json::Value>(&req.2).unwrap()).collect::<Vec<_>>();
    let messages=serde_json::json!([{"role":"system","content":"fixture system"},{"role":"user","content":"fixture user"}]);
    assert_eq!(payloads[0],serde_json::json!({"model":"model","messages":messages,"stream":false,"think":false,"keep_alive":"30m","options":{"temperature":0.2,"num_predict":100}}));
    assert_eq!(payloads[1],serde_json::json!({"model":"model","messages":messages,"stream":false,"temperature":0.2,"max_completion_tokens":321,"reasoning_effort":"high"}));
    assert_eq!(payloads[2],serde_json::json!({"model":"model","messages":messages,"stream":false,"temperature":1,"max_tokens":321,"reasoning_effort":"high"}));
    assert_eq!(payloads[3],serde_json::json!({"model":"model","prompt":"","stream":false,"keep_alive":"30m"}));
    assert_eq!(runner.requests[0].1,"key");
    assert_eq!(runner.requests[3].1,"");
    assert!(runner.requests.iter().all(|r|r.3==Duration::from_secs_f64(7.25)));
}
#[test]
fn invalid_route_or_mode_and_status_once() {
    let mut runner=FixtureRunner { requests:vec![],status:503 };
    let history=vec![("user".into(),"fixture".into())];
    assert!(reply_with("https://fixture.invalid/chat","key","ollama","model",&history,1,"high",1.,None,&mut runner).is_err());
    assert!(reply_with("http://fixture.invalid/chat","key","unknown","model",&history,1,"high",1.,None,&mut runner).is_err());
    assert!(reply_with("http://fixture.invalid/chat","key","glm-fallback","model",&history,1,"medium",1.,None,&mut runner).is_err());
    assert!(reply_with("http://fixture.invalid/chat","key","ollama","model",&[("tool".into(),"fixture".into())],1,"high",1.,None,&mut runner).is_err());
    assert!(runner.requests.is_empty());
    assert_eq!(reply_with("http://fixture.invalid/chat","key","ollama","model",&history,1,"high",1.,None,&mut runner).unwrap().status,503);
    assert_eq!(runner.requests.len(),1);
}
#[cfg(feature="semantic-custom-ca")]
#[test]
fn actual_proven_https_llm_uses_exact_pinned_trust() {
    const CA:&[u8]=include_bytes!("../tests/fixtures/semantic_fictional_ca.pem");
    let mut runner=FixtureRunner { requests:vec![],status:200 };
    reply_with("https://fixture.invalid/chat","key","ollama","model",&[("user".into(),"fixture".into())],1,"high",1.,Some(CA),&mut runner).unwrap();
    warm_with("https://fixture.invalid/generate","model",1.,Some(CA),&mut runner).unwrap();
    assert!(runner.requests.iter().all(|r|r.4));
}
