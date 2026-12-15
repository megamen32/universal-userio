mod fixtures;
mod normalize;

use serde_json::{json, Value};
use std::io::Read;
use tiny_http::{Header, Response, Server, StatusCode};

fn synthetic() -> Value {
    let profile = opentele2_core::api::ApiProfile {
        api_id: 1, api_hash: "synthetic".into(), device_model: "UserIO synthetic".into(),
        system_version: "test".into(), app_version: "test".into(), lang_code: "en".into(),
        system_lang_code: "en".into(), lang_pack: String::new(),
    };
    let params = opentele2_grammers::connection_params(&profile);
    let _client_type = std::any::type_name::<grammers_client::Client>();
    json!({"text":fixtures::message(), "poll":normalize::media(&fixtures::poll()),
        "document":normalize::media(&fixtures::document()),
        "login":{"owner":"not_logged_in","bot":"not_logged_in"},
        "application_device":params.device_model})
}

fn execute(request: &Value) -> Value {
    let id = request.get("request_id").and_then(Value::as_str).unwrap_or("");
    let error = |code| json!({"version":1,"request_id":id,"ok":false,"error":{"code":code}});
    if request.get("version") != Some(&json!(1)) || id.is_empty() || request.get("account_ref").and_then(Value::as_str) != Some("synthetic-account") {
        return error("invalid_request");
    }
    if request.get("operation").and_then(Value::as_str) != Some("channels.read") { return error("unsupported_operation"); }
    let Some(input) = request.get("input").and_then(Value::as_object) else { return error("invalid_request") };
    if input.len() != 1 { return error("invalid_request"); }
    let result = if let Some(id) = input.get("chat_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        json!({"chat":{"id":id,"messages":[]}})
    } else if let Some(id) = input.get("message_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        if id != "synthetic-message" { return error("not_found"); }
        json!({"message":{"message_id":id,"source":"telegram","body":"Synthetic message","fixture":synthetic()}})
    } else { return error("invalid_request") };
    json!({"version":1,"request_id":id,"ok":true,"result":result})
}

fn serve() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let token = std::env::var("USERIO_SYNTHETIC_TOKEN")?;
    if token.is_empty() { return Err("empty token".into()); }
    let address = std::env::var("USERIO_SYNTHETIC_ADDR").unwrap_or_else(|_| "127.0.0.1:0".into());
    let addr: std::net::SocketAddr = address.parse()?;
    if !addr.ip().is_loopback() { return Err("synthetic server requires loopback".into()); }
    let server = Server::http(addr)?;
    println!("{}", server.server_addr());
    for mut request in server.incoming_requests() {
        let authorized = request.headers().iter().any(|h| h.field.equiv("Authorization") && h.value.as_str() == format!("Bearer {token}"));
        let (status, body) = if !authorized { (401, json!({"error":"unauthorized"})) }
        else if request.method().as_str() == "GET" && request.url() == "/v1/capabilities" {
            (200, json!({"version":1,"capabilities":["channels.read"]}))
        } else if request.method().as_str() == "POST" && request.url() == "/v1/execute" {
            let mut bytes = Vec::new();
            let _ = request.as_reader().take(65537).read_to_end(&mut bytes);
            let body = if bytes.len() <= 65536 { serde_json::from_slice(&bytes).unwrap_or(Value::Null) } else { Value::Null };
            (200, execute(&body))
        } else { (404, json!({"error":"not_found"})) };
        let response = Response::from_string(body.to_string()).with_status_code(StatusCode(status))
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap());
        let _ = request.respond(response);
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match std::env::args().nth(1).as_deref() {
        Some("--synthetic") => println!("{}", synthetic()),
        Some("--serve-synthetic") => serve()?,
        _ => return Err("only --synthetic or --serve-synthetic are available; production is not implemented".into()),
    }
    Ok(())
}
