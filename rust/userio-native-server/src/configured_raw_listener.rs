//! Explicit compile-feature + CLI raw loopback transport only.
//! The default tiny_http bootstrap and probes remain unchanged.
use super::{STOP, STOP_POLL};
use std::{
    io::{self, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};
use userio_native_server::{InFlightRequests, Reply};
use userio_read_store::{NativeConfiguredMetadataTransport, NativeReadReply, NativeWebSessionReply, NativePhoneAudioReply};

#[path = "receiver_finally.rs"]
mod receiver_finally;
#[path = "receiver_write_deadline.rs"]
mod receiver_write_deadline;

fn reply_from_read(reply: NativeReadReply) -> Reply {
    Reply {
        status: reply.status,
        body: reply.body,
    }
}

fn raw_response(reply: Reply, allow_get: bool) -> Vec<u8> {
    raw_response_body(reply, allow_get, None)
}

fn raw_runtime_response(reply: NativeReadReply) -> Vec<u8> {
    raw_typed_metadata_success(reply, |reply| reply.runtime_release_wire_body())
}

fn raw_capability_preferences_response(reply: NativeReadReply) -> Vec<u8> {
    raw_typed_metadata_success(reply, |reply| reply.capability_preferences_wire_body())
}

fn raw_boolean_preference_response(reply: NativeReadReply, path: &str) -> Vec<u8> {
    raw_typed_metadata_success(reply, |reply| reply.boolean_preference_wire_body(path))
}

fn raw_typed_metadata_success(
    reply: NativeReadReply,
    encode: impl FnOnce(&NativeReadReply) -> Option<Vec<u8>>,
) -> Vec<u8> {
    if reply.status != 200 {
        // Actual authentication/read refusal is untouched.
        return raw_response(reply_from_read(reply), false);
    }
    match encode(&reply) {
        Some(body) => raw_response_body(reply_from_read(reply), false, Some(body)),
        // Never emit an unproven successful typed metadata envelope.
        None => raw_response(
            Reply {
                status: 503,
                body: serde_json::json!({"error":"read service unavailable"}),
            },
            false,
        ),
    }
}

fn raw_analysis_policy_response(reply: NativeReadReply) -> Vec<u8> {
    match reply.analysis_policy_wire_body() {
        Some(body) => raw_response_body(reply_from_read(reply), false, Some(body)),
        // Missing/unsupported typed success is not a valid legacy response.
        None if reply.status == 200 => raw_response(
            Reply {
                status: 503,
                body: serde_json::json!({"error":"read service unavailable"}),
            },
            false,
        ),
        // This is an actual authorization or other existing refusal, not a
        // recognized route-local legacy error. Preserve the original reply.
        None => raw_response(reply_from_read(reply), false),
    }
}

/// The context reply is the ordered bytes from its one verified store read;
/// do not parse or serialize it a second time through a generic Value.
fn raw_context_wire_response(reply: Result<Vec<u8>, NativeReadReply>) -> Vec<u8> {
    match reply {
        Ok(bytes) => frame_raw_response(200, "OK", "application/json; charset=utf-8", bytes, false),
        Err(reply) => raw_response(reply_from_read(reply), false),
    }
}

fn raw_response_body(reply: Reply, allow_get: bool, typed_wire: Option<Vec<u8>>) -> Vec<u8> {
    // The exact admitted initialized notification is a one-way legacy
    // request. Do not invent a JSON response body or run another operation.
    if reply.status == 202 && reply.body.is_null() && typed_wire.is_none() {
        return b"HTTP/1.1 202 Accepted\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec();
    }
    let (status, reason, body) = match reply.status {
        200 => (200, "OK", reply.body),
        201 => (201, "Created", reply.body),
        202 => (202, "Accepted", reply.body),
        400 => (400, "Bad Request", reply.body),
        401 => (401, "Unauthorized", reply.body),
        403 => (403, "Forbidden", reply.body),
        404 => (404, "Not Found", reply.body),
        405 => (405, "Method Not Allowed", reply.body),
        408 => (408, "Request Timeout", reply.body),
        409 => (409, "Conflict", reply.body),
        502 => (502, "Bad Gateway", reply.body),
        503 => (503, "Service Unavailable", reply.body),
        _ => (
            500,
            "Internal Server Error",
            serde_json::json!({"error":"request_unavailable"}),
        ),
    };
    let (body, content_type) = match (status, typed_wire) {
        (200 | 403 | 404, Some(body)) => (body, "application/json; charset=utf-8"),
        _ => (body.to_string().into_bytes(), "application/json"),
    };
    frame_raw_response(status, reason, content_type, body, allow_get)
}

fn frame_raw_response(
    status: u16,
    reason: &str,
    content_type: &str,
    body: Vec<u8>,
    allow_get: bool,
) -> Vec<u8> {
    let allow = if status == 405 {
        if allow_get {
            "Allow: GET\r\n"
        } else {
            "Allow: \r\n"
        }
    } else {
        ""
    };
    let mut result = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\nContent-Length: {}\r\n{allow}\r\n",
        body.len(),
    ).into_bytes();
    result.extend_from_slice(&body);
    result
}

fn raw_web_session_response(reply:NativeWebSessionReply)->Vec<u8> {
    match reply {
        NativeWebSessionReply::Redirect{location,cookie} if location.starts_with('/') && !location.starts_with("//")
            && location.is_ascii() && !location.chars().any(char::is_control)
            && cookie.as_deref().map_or(true,|value|value.is_ascii() && !value.chars().any(char::is_control)) => {
            let cookie_header=cookie.map(|value|format!("Set-Cookie: {value}\r\n")).unwrap_or_default();
            format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\n{cookie_header}Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").into_bytes()
        }
        NativeWebSessionReply::Static{content_type,body}=>frame_raw_response(200,"OK",content_type,body,false),
        NativeWebSessionReply::Html(body)=>frame_raw_response(200,"OK","text/html; charset=utf-8",body,false),
        NativeWebSessionReply::InvalidHtml(body)=>frame_raw_response(401,"Unauthorized","text/html; charset=utf-8",body,false),
        NativeWebSessionReply::Json(reply)=>raw_response(reply_from_read(reply),false),
        _=>raw_response(Reply{status:503,body:serde_json::json!({"error":"login service unavailable"})},false),
    }
}

fn write_phone_audio_reply(mut reply:NativePhoneAudioReply,stream:&mut TcpStream){
    let Some(deadline)=Instant::now().checked_add(Duration::from_secs(2)) else{return;};
    let mut write=|bytes:&[u8]|receiver_write_deadline::write_response_before(bytes,deadline,Instant::now,|part,remaining|{
        stream.set_write_timeout(Some(remaining))?;stream.write(part)
    });
    match &mut reply{
        NativePhoneAudioReply::Json{reply,unsatisfied_size:Some(size)} if reply.status==416=>{
            let body=reply.body.to_string();
            let response=format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\nContent-Range: bytes */{size}\r\nContent-Length: {}\r\n\r\n{body}",body.len());
            let _=write(response.as_bytes());
        }
        NativePhoneAudioReply::Json{reply,..}=>{
            let response=raw_response(Reply{status:reply.status,body:reply.body.clone()},false);
            let _=write(&response);
        }
        NativePhoneAudioReply::Stream(audio)=>{
            if !audio.verify_before_response(){
                let response=raw_response(Reply{status:503,body:serde_json::json!({"error":"call recording unavailable"})},false);
                let _=write(&response);
                return;
            }

            let reason=if audio.status()==206{"Partial Content"}else{"OK"};
            let range=audio.content_range().map(|value|format!("Content-Range: {value}\r\n")).unwrap_or_default();
            let head=format!("HTTP/1.1 {} {reason}\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nCache-Control: private, no-store\r\nContent-Disposition: inline; filename=\"{}.wav\"\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n{range}\r\n",audio.status(),audio.content_length(),audio.track());
            if write(head.as_bytes()).is_err(){return;}
            let mut chunk=[0u8;65536];
            while !STOP.load(Ordering::Relaxed)&&Instant::now()<deadline{
                match audio.read_next(&mut chunk){
                    Ok(0)|Err(_)=>return,
                    Ok(n)=>{if write(&chunk[..n]).is_err(){return;}}
                }
            }
        }
    }
}

fn serve_one(runtime: &NativeConfiguredMetadataTransport, mut stream: TcpStream) {
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    let response = match runtime.receive_dispatch_request(&mut stream) {
        Ok(request) => {
            if STOP.load(Ordering::Relaxed) {
                return;
            }
            if request.method()=="GET" && NativeConfiguredMetadataTransport::is_phone_audio_target(request.raw_target()){
                let reply=runtime.serve_phone_audio_received(request);
                write_phone_audio_reply(reply,&mut stream);
                return;
            } else if request.method()=="POST" && request.raw_target()=="/auth/session" {
                raw_web_session_response(runtime.serve_web_session_received(request))
            } else if (request.method()=="GET" && request.raw_target().split_once('?').map_or(request.raw_target(),|(path,_)|path)=="/login")
                || (request.method()=="POST" && request.raw_target()=="/auth/logout") {
                raw_web_session_response(runtime.serve_web_lifecycle_received(request))
            } else if request.method()=="GET" && request.raw_target().split('?').next().is_some_and(|path|matches!(path,"/"|"/welcome"|"/app")||path.starts_with("/app/")||path.starts_with("/assets/")||path.starts_with("/app-assets/")) {
                raw_web_session_response(runtime.serve_frontend_received(request))
            } else if request.method() == "GET" && request.raw_target() == "/v1/preferences/context" {
                raw_context_wire_response(runtime.serve_context_wire_received(request))
            } else {
                let allow_get = matches!(request.raw_target(), "/healthz" | "/readyz");
                let fallback = userio_native_server::route(request.method(), request.raw_target());
                let is_runtime_get = request.method() == "GET"
                    && request.raw_target().split('?').next() == Some("/v1/runtime");
                let is_analysis_policy_get = request.method() == "GET"
                    && request.raw_target().split('?').next().is_some_and(|path| {
                        path.starts_with("/v1/conversations/") && path.ends_with("/analysis-policy")
                    });
                let is_capability_preferences_get = request.method() == "GET"
                    && request.raw_target() == "/v1/preferences/capabilities";
                // Retain only the fixed literal target before consuming the
                // actual authenticated request. No caller-selected output key.
                let boolean_preference_path = match (request.method(), request.raw_target()) {
                    ("GET", "/v1/preferences/reading") => Some("/v1/preferences/reading"),
                    ("GET", "/v1/preferences/ai") => Some("/v1/preferences/ai"),
                    ("GET", "/v1/preferences/send") => Some("/v1/preferences/send"),
                    _ => None,
                };
                match runtime.serve_dispatch_received(request) {
                    Some(reply) if is_runtime_get => raw_runtime_response(reply),
                    Some(reply) if is_analysis_policy_get => raw_analysis_policy_response(reply),
                    Some(reply) if is_capability_preferences_get => {
                        raw_capability_preferences_response(reply)
                    }
                    Some(reply) => match boolean_preference_path {
                        Some(path) => raw_boolean_preference_response(reply, path),
                        None => raw_response(reply_from_read(reply), allow_get),
                    },
                    None => raw_response(fallback, allow_get),
                }
            }
        }
        Err(reply) => raw_response(reply_from_read(reply), false),
    };
    // One bounded raw request and one JSON response; only the private exact
    // primary POST may read its retained body after admission checks. Never
    // reuse or pipeline the connection.
    // The existing owner list bounds row count and previews for GET.
    // A per-syscall socket timeout is not a total response deadline. Keep
    // the same two-second budget across short writes and interruptions;
    // closing this single-use unbuffered TCP stream never retries delivery.
    if let Some(deadline) = Instant::now().checked_add(Duration::from_secs(2)) {
        let _ = receiver_write_deadline::write_response_before(
            &response,
            deadline,
            Instant::now,
            |bytes, remaining| {
                stream.set_write_timeout(Some(remaining))?;
                stream.write(bytes)
            },
        );
    }
}

pub(super) fn run(port: u16) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Invalid explicit selection refuses to start, no fallback to another
    // policy/store. No writable owner, provider or full readiness signal.
    let runtime =
        NativeConfiguredMetadataTransport::from_current_process().map_err(io::Error::other)?;
    run_transport(port, runtime, "configured_metadata_unverified")
}

#[cfg(all(
    target_os = "linux", target_pointer_width = "64", any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite"
))]
pub(super) fn run_staged(
    port: u16, backup: &std::path::Path, digest: &str,
    stage: &std::path::Path, evidence: &std::path::Path, intent_digest: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let runtime = NativeConfiguredMetadataTransport::from_restored_stage(backup, digest, stage, evidence, intent_digest).map_err(io::Error::other)?;
    run_transport(port, runtime, "selected_stage_writer_not_deployment_ready")
}

fn run_transport(
    port: u16, runtime: NativeConfiguredMetadataTransport, status: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if STOP.load(Ordering::Relaxed) {
        return Ok(());
    }
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))?;
    let std::net::SocketAddr::V4(bound) = listener.local_addr()? else {
        return Err(io::Error::other("listener is not IPv4 loopback").into());
    };
    if *bound.ip() != Ipv4Addr::LOCALHOST || bound.port() == 0 {
        return Err(io::Error::other("listener is not IPv4 loopback").into());
    }
    listener.set_nonblocking(true)?;
    if STOP.load(Ordering::Relaxed) {
        return Ok(());
    }
    eprintln!("userio-native-server: read_startup={status}");
    {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "USERIO_NATIVE_LISTEN={bound}")?;
        stdout.flush()?;
    }
    let inflight = InFlightRequests::new();
    #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite",feature="sms-native-provider-config"))]
    let worker_epoch=Instant::now();
    receiver_finally::run_accept_and_drain(
        || {
            while !STOP.load(Ordering::Relaxed) {
                #[cfg(all(target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite",feature="sms-native-provider-config"))]
                runtime.poll_staged_sms_acceptance(||worker_epoch.elapsed().as_secs_f64()).map_err(io::Error::other)?;
                match listener.accept() {
                    Ok((stream, _)) if !STOP.load(Ordering::Relaxed) => {
                        let _request = inflight
                            .track()
                            .map_err(|_| io::Error::other("request lifecycle unavailable"))?;
                        serve_one(&runtime, stream);
                    }
                    Ok(_) => break,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(STOP_POLL)
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        },
        || {
            // No new accepts after return, including a fatal accept/track
            // failure. Run the existing process-selected bounded drain once,
            // just as legacy serve_forever's finally block does.
            let abandoned = inflight
                .drain_current_process_shutdown()
                .map_err(|_| io::Error::other("request drain unavailable"))?;
            if abandoned != 0 {
                eprintln!("userio-native-server: {abandoned} requests remain after drain");
            }
            Ok(())
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runtime_release_wire_is_exact_legacy_body_and_preserves_receiver_guards() {
        use serde_json::json;
        let verified = json!({"schema_version":1,"commit":"a".repeat(40),"manifest_sha256":"b".repeat(64),"verified":true});
        let unverified =
            json!({"schema_version":1,"commit":null,"manifest_sha256":null,"verified":false});
        let expected_verified=format!("{{\"schema_version\": 1, \"commit\": \"{}\", \"manifest_sha256\": \"{}\", \"verified\": true}}", "a".repeat(40),"b".repeat(64));
        for (body,expected) in [(verified,expected_verified),(unverified,"{\"schema_version\": 1, \"commit\": null, \"manifest_sha256\": null, \"verified\": false}".to_owned())] {
            let response=raw_runtime_response(NativeReadReply{status:200,body});
            let text=std::str::from_utf8(&response).unwrap();
            let (head,wire)=text.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with("HTTP/1.1 200 OK"));
            assert!(head.contains("\r\nContent-Type: application/json; charset=utf-8"));
            assert!(head.contains("\r\nCache-Control: no-store"));
            assert!(head.contains("\r\nX-Content-Type-Options: nosniff"));
            assert!(head.contains(&format!("\r\nContent-Length: {}",wire.len())));
            assert_eq!(wire,expected);
        }
        for reply in [
            NativeReadReply {
                status: 200,
                body: json!({"verified":true,"foreign":"fictional"}),
            },
            NativeReadReply {
                status: 503,
                body: json!({"error":"read service unavailable"}),
            },
        ] {
            let response = raw_runtime_response(reply);
            let text = std::str::from_utf8(&response).unwrap();
            assert!(text.starts_with("HTTP/1.1 503 Service Unavailable"));
            assert!(!text.contains("foreign"));
            assert!(!text.contains("verified"));
        }
    }

    #[test]
    fn actual_analysis_policy_wire_preserves_dynamic_legacy_bytes_and_local_errors() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../userio-read-store/tests/fixtures/owner_analysis_policy_wire.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let wire = &case["wire"];
            let status = wire["status"].as_u64().unwrap() as u16;
            let expected = wire["body"].as_str().unwrap();
            let body = serde_json::from_str(expected).unwrap();
            let response = raw_analysis_policy_response(NativeReadReply { status, body });
            let text = std::str::from_utf8(&response).unwrap();
            let (head, actual) = text.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with(&format!("HTTP/1.1 {status} ")));
            assert!(head.contains("\r\nContent-Type: application/json; charset=utf-8"));
            assert!(head.contains("\r\nCache-Control: no-store"));
            assert!(head.contains("\r\nX-Content-Type-Options: nosniff"));
            assert!(head.contains(&format!("\r\nContent-Length: {}", actual.len())));
            assert_eq!(actual, expected, "{}", case["name"]);
        }
        let reply = NativeReadReply {
            status: 403,
            body: serde_json::json!({"error":"forbidden"}),
        };
        let generic = raw_response(
            Reply {
                status: 403,
                body: reply.body.clone(),
            },
            false,
        );
        assert_eq!(raw_analysis_policy_response(reply), generic);
        let reply = NativeReadReply {
            status: 503,
            body: serde_json::json!({"error":"read service unavailable"}),
        };
        let generic = raw_response(
            Reply {
                status: 503,
                body: reply.body.clone(),
            },
            false,
        );
        assert_eq!(raw_analysis_policy_response(reply), generic);
        let invalid = NativeReadReply {
            status: 200,
            body: serde_json::json!({"analysis_policy":{"foreign":"fictional"}}),
        };
        let response = raw_analysis_policy_response(invalid);
        let text = std::str::from_utf8(&response).unwrap();
        assert!(text.starts_with("HTTP/1.1 503 Service Unavailable"));
        assert!(!text.contains("foreign"));
    }

    #[test]
    fn actual_capability_preference_wire_preserves_legacy_order_without_minting_authority() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../userio-read-store/tests/fixtures/owner_capability_preferences.json"
        ))
        .unwrap();
        for case in fixture.as_array().unwrap() {
            let caps = &case["capabilities"];
            let expected=format!("{{\"capabilities\": {{\"read\": {}, \"subscribe\": {}, \"download\": {}, \"send\": {}}}}}",caps["read"],caps["subscribe"],caps["download"],caps["send"]);
            let response = raw_capability_preferences_response(NativeReadReply {
                status: 200,
                body: serde_json::json!({"capabilities":caps}),
            });
            let text = std::str::from_utf8(&response).unwrap();
            let (head, body) = text.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with("HTTP/1.1 200 OK"));
            assert!(head.contains("\r\nContent-Type: application/json; charset=utf-8"));
            assert!(head.contains("\r\nCache-Control: no-store"));
            assert!(head.contains("\r\nX-Content-Type-Options: nosniff"));
            assert!(head.contains(&format!("\r\nContent-Length: {}", body.len())));
            assert_eq!(body, expected);
        }
        let denied = NativeReadReply {
            status: 503,
            body: serde_json::json!({"error":"read service unavailable"}),
        };
        let generic = raw_response(
            Reply {
                status: 503,
                body: denied.body.clone(),
            },
            false,
        );
        assert_eq!(raw_capability_preferences_response(denied), generic);
        let invalid = NativeReadReply {
            status: 200,
            body: serde_json::json!({"capabilities":{"read":true,"subscribe":true,"download":true,"send":"foreign"}}),
        };
        let response = raw_capability_preferences_response(invalid);
        let text = std::str::from_utf8(&response).unwrap();
        assert!(text.starts_with("HTTP/1.1 503 Service Unavailable"));
        assert!(!text.contains("foreign"));
    }

    #[test]
    fn raw_context_wire_is_sent_directly_with_secure_length_and_refusal() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../userio-read-store/tests/fixtures/owner_context_wire.json"
        ))
        .unwrap();
        let expected = fixture[0]["body"].as_str().unwrap();
        let response = raw_context_wire_response(Ok(expected.as_bytes().to_vec()));
        let text = std::str::from_utf8(&response).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK"));
        assert!(head.contains("\r\nContent-Type: application/json; charset=utf-8"));
        assert!(head.contains("\r\nCache-Control: no-store"));
        assert!(head.contains("\r\nX-Content-Type-Options: nosniff"));
        assert!(head.contains(&format!("\r\nContent-Length: {}", body.len())));
        assert_eq!(body, expected);
        let denied = NativeReadReply {
            status: 403,
            body: serde_json::json!({"error":"forbidden"}),
        };
        let generic = raw_response(
            Reply {
                status: 403,
                body: denied.body.clone(),
            },
            false,
        );
        assert_eq!(raw_context_wire_response(Err(denied)), generic);
    }

    #[test]
    fn actual_boolean_preference_wire_preserves_exact_existing_display_only_body() {
        for (path, key) in [
            ("/v1/preferences/reading", "auto_read"),
            ("/v1/preferences/ai", "paused"),
            ("/v1/preferences/send", "send_enabled"),
        ] {
            for value in [true, false] {
                let mut object = serde_json::Map::new();
                object.insert(key.to_owned(), serde_json::json!(value));
                let response = raw_boolean_preference_response(
                    NativeReadReply {
                        status: 200,
                        body: serde_json::Value::Object(object),
                    },
                    path,
                );
                let text = std::str::from_utf8(&response).unwrap();
                let (head, body) = text.split_once("\r\n\r\n").unwrap();
                assert!(head.starts_with("HTTP/1.1 200 OK"));
                assert!(head.contains("\r\nContent-Type: application/json; charset=utf-8"));
                assert!(head.contains("\r\nCache-Control: no-store"));
                assert!(head.contains("\r\nX-Content-Type-Options: nosniff"));
                assert!(head.contains(&format!("\r\nContent-Length: {}", body.len())));
                assert_eq!(body, format!("{{\"{key}\": {value}}}"));
            }
        }
        let denied = NativeReadReply {
            status: 403,
            body: serde_json::json!({"error":"forbidden"}),
        };
        let generic = raw_response(
            Reply {
                status: 403,
                body: denied.body.clone(),
            },
            false,
        );
        assert_eq!(
            raw_boolean_preference_response(denied, "/v1/preferences/reading"),
            generic
        );
        for (path, body) in [
            (
                "/v1/preferences/reading",
                serde_json::json!({"auto_read":true,"foreign":"fictional"}),
            ),
            ("/v1/preferences/ai", serde_json::json!({"auto_read":true})),
            (
                "/v1/preferences/send",
                serde_json::json!({"send_enabled":"foreign"}),
            ),
            (
                "/v1/preferences/unknown",
                serde_json::json!({"auto_read":true}),
            ),
        ] {
            let response =
                raw_boolean_preference_response(NativeReadReply { status: 200, body }, path);
            let text = std::str::from_utf8(&response).unwrap();
            assert!(text.starts_with("HTTP/1.1 503 Service Unavailable"));
            assert!(!text.contains("foreign"));
        }
    }

    #[test]
    fn actual_local_create_response_retains_201_and_json_body(){
        let reply=Reply{status:201,body:serde_json::json!({"conversation":{"id":"fixture-local"}})};
        let raw=raw_response(reply,false);
        let text=std::str::from_utf8(&raw).unwrap();
        assert!(text.starts_with("HTTP/1.1 201 Created\r\n"));
        assert!(text.ends_with("{\"conversation\":{\"id\":\"fixture-local\"}}"));
    }

    #[test]
    fn initialized_notification_response_has_no_body() {
        let reply = Reply {
            status: 202,
            body: serde_json::Value::Null,
        };
        let raw = raw_response(reply, false);
        let text = std::str::from_utf8(&raw).unwrap();
        assert!(text.starts_with("HTTP/1.1 202 Accepted\r\n"));
        assert!(text.contains("Content-Length: 0\r\n"));
        assert!(text.ends_with("\r\n\r\n"));
    }

    #[test]
    fn exact_probe_and_method_response_framing_without_socket() {
        for (method, target, status, allow) in [
            ("GET", "/healthz", 200, None),
            ("GET", "/readyz", 503, None),
            ("GET", "/v1/accounts", 404, None),
            ("POST", "/healthz", 405, Some("Allow: GET")),
            ("POST", "/unknown", 405, Some("Allow: ")),
        ] {
            let response = raw_response(
                userio_native_server::route(method, target),
                matches!(target, "/healthz" | "/readyz"),
            );
            let text = std::str::from_utf8(&response).unwrap();
            let (head, body) = text.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with(&format!("HTTP/1.1 {status} ")));
            assert!(head.contains("\r\nConnection: close"));
            assert!(head.contains(&format!("\r\nContent-Length: {}", body.len())));
            match allow {
                Some(allow) => assert!(head.contains(&format!("\r\n{allow}"))),
                None => assert!(!head.contains("\r\nAllow:")),
            }
        }
    }
}
