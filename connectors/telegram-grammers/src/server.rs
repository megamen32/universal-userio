use crate::store::Config;
use serde_json::{json, Value};
use std::io::Read;
use tiny_http::{Header, Response, Server, StatusCode};

pub enum VerifiedOwner { Client(crate::native::RunningClient), Synthetic(crate::lifecycle::SyntheticRunner) }
impl VerifiedOwner {
    async fn read(&self, config:&Config, id:&str)->Result<Value,&'static str> {
        let db=std::path::Path::new(&config.db);
        match self {
            Self::Client(owner) => owner.read_stored(db,&config.user,&config.account,id).await,
            Self::Synthetic(owner) => owner.read_stored(db,&config.user,&config.account,id).await,
        }
    }
}
fn execute(config: &Config, request: &Value, owner:Option<(&VerifiedOwner,&tokio::runtime::Runtime)>) -> Value {
    let id = request.get("request_id").and_then(Value::as_str).unwrap_or("");
    let error = |code| json!({"version":1,"request_id":id,"ok":false,"error":{"code":code}});
    if request.get("version") != Some(&json!(1)) || id.is_empty() { return error("invalid_request"); }
    if request.get("account_ref").and_then(Value::as_str) != Some(&config.account) { return error("forbidden"); }
    if request.get("operation").and_then(Value::as_str) != Some("channels.read") { return error("unsupported_operation"); }
    let Some(input) = request.get("input").and_then(Value::as_object) else { return error("invalid_request") };
    if input.len() != 1 || !input.iter().all(|(key, value)|
        (key == "chat_id" || key == "message_id") && value.as_str().is_some_and(|s| !s.is_empty())) {
        return error("invalid_request");
    }
    let Ok(mut result) = config.read(&Value::Object(input.clone())) else { return error("unavailable") };
    if let Some(code) = result.get("error").and_then(Value::as_str) { return error(code); }
    if let (Some((owner,runtime)),Some(message_id)) = (owner,input.get("message_id").and_then(Value::as_str)) {
        let Ok(native)=runtime.block_on(owner.read(config,message_id)) else { return error("unavailable") };
        let message=&mut result["message"];
        message["body"]=native["body"].clone();
        message["received_at"]=native["received_at"].clone();
        if let Some(poll)=native.get("poll") { message["poll"]=poll.clone(); }
    }
    json!({"version":1,"request_id":id,"ok":true,"result":result})
}

pub fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let config = Config::from_environment()?;
    let address: std::net::SocketAddr = std::env::var("USERIO_CONNECTOR_ADDR")?.parse()?;
    if !address.ip().is_loopback() { return Err("connector requires loopback; use a trusted TLS proxy".into()); }
    let server = Server::http(address)?;
    serve(server,config,None)
}
pub fn serve(server:Server,config:Config,owner:Option<(&VerifiedOwner,&tokio::runtime::Runtime)>)->Result<(),Box<dyn std::error::Error + Send + Sync>> {
    println!("{}", server.server_addr());
    for mut request in server.incoming_requests() {
        let token = std::fs::read_to_string(&config.token_file).ok();
        let authorized = token.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.chars().any(char::is_whitespace))
            .is_some_and(|token| request.headers().iter().any(|h| h.field.equiv("Authorization") && h.value.as_str() == format!("Bearer {token}")));
        let (status, body) = if !authorized { (401, json!({"error":"unauthorized"})) }
        else if request.method().as_str() == "GET" && request.url() == "/v1/capabilities" {
            (200, json!({"version":1,"capabilities":["channels.read"]}))
        } else if request.method().as_str() == "POST" && request.url() == "/v1/execute" {
            let mut bytes = Vec::new();
            let read = request.as_reader().take(65537).read_to_end(&mut bytes);
            let body = if read.is_ok() && bytes.len() <= 65536 { serde_json::from_slice(&bytes).unwrap_or(Value::Null) } else { Value::Null };
            (200, execute(&config, &body,owner))
        } else { (404, json!({"error":"not_found"})) };
        let response = Response::from_string(body.to_string()).with_status_code(StatusCode(status))
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap());
        let _ = request.respond(response);
    }
    Ok(())
}
