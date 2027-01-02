use super::*;
use crate::{
    auth_startup_config::fictional_auth_startup,
    read_process_startup::{
        combined_selection::fictional_pair,
        select_startup,
        trusted_composition::tests::{configured_metadata::configured_fixture, Fixture},
    },
};
use std::fs;

const HOST: &str = "127.0.0.1:8123";
const AUTH: &str = "Bearer fictional-native-raw";
fn fixture(fixture: &Fixture) -> (NativeConfiguredMetadataTransport, std::path::PathBuf) {
    let path = configured_fixture(fixture, "native-raw-transport.sqlite");
    let read = select_startup(|name| match name {
        "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
        "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
        _ => panic!("unexpected fictional selector"),
    })
    .unwrap();
    let auth = fictional_auth_startup("fictional-native-raw", "").unwrap();
    let runtime = fictional_pair(read, auth)
        .unwrap()
        .open_combined_read_runtime()
        .unwrap();
    (NativeConfiguredMetadataTransport { runtime: TransportRuntime::Read(runtime) }, path)
}

fn request<'a>(
    transport: &'a NativeConfiguredMetadataTransport,
    method: &str,
    target: &str,
    headers: &str,
) -> Result<NativeConfiguredRequest<'a>, NativeReadReply> {
    let raw = format!("{method} {target} HTTP/1.1\r\nHost: {HOST}\r\n{headers}\r\n");
    let head =
        raw_http_head::parse_fixture_head(raw.into_bytes(), HOST).map_err(receive_refusal)?;
    Ok(NativeConfiguredRequest { transport, head })
}

fn add_primary_fixture(path: &std::path::Path) -> String {
    use crate::private_token_digest::credential_digest;
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch("CREATE TABLE workspace_triage_settings(user_id TEXT PRIMARY KEY,enabled INTEGER,threshold REAL,min_confidence REAL,revision INTEGER,updated_at REAL);
        INSERT INTO workspace_triage_settings VALUES('fictional-other-owner',0,0.2,0.9,7,11.25),('fictional-configured-owner',1,1.0,0.0,99,88.5);").unwrap();
    let linked_candidate = format!("{}.{}", "a".repeat(32), "b".repeat(64));
    for (id, owner, token, scope) in [
        (
            "direct",
            "fictional-other-owner",
            "fixture-primary-full",
            "full_access",
        ),
        (
            "denied",
            "fictional-configured-owner",
            "fixture-primary-read-disabled",
            "full_access",
        ),
        (
            "readonly",
            "fictional-other-owner",
            "fixture-primary-readonly",
            "read_only",
        ),
        (
            "linked",
            "fictional-other-owner",
            linked_candidate.as_str(),
            "full_access",
        ),
    ] {
        db.execute(
            "INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope) VALUES(?1,?2,?3,'personal','access',?4)",
            rusqlite::params![id, owner, credential_digest(token).as_slice(), scope],
        ).unwrap();
    }
    linked_candidate
}

fn primary_request(
    transport: &NativeConfiguredMetadataTransport,
    headers: &str,
    body: &serde_json::Value,
    send_body: bool,
) -> NativeReadReply {
    use std::{io::Write, net::TcpListener};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let mut client = TcpStream::connect(address).unwrap();
    let bytes = body.to_string();
    write!(
        client,
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n{headers}\r\n",
        bytes.len()
    )
    .unwrap();
    if send_body {
        client.write_all(bytes.as_bytes()).unwrap();
    }
    let (mut stream, _) = listener.accept().unwrap();
    let reply = match transport.receive_dispatch_request(&mut stream) {
        Ok(request) => {
            assert_eq!(request.method(), "POST");
            assert_eq!(request.raw_target(), "/mcp");
            transport
                .serve_dispatch_received(request)
                .expect("exact primary never falls back")
        }
        Err(reply) => reply,
    };
    drop(client);
    reply
}

#[path = "native_raw_configured_transport_tests/metadata.rs"]
mod metadata;
#[path = "native_raw_configured_transport_tests/context.rs"]
mod context;
#[path = "native_raw_configured_transport_tests/primary_admission.rs"]
mod primary_admission;
#[path = "native_raw_configured_transport_tests/workspace.rs"]
mod workspace;
#[path = "native_raw_configured_transport_tests/conversations.rs"]
mod conversations;
#[path = "native_raw_configured_transport_tests/policy.rs"]
mod policy;
#[path = "native_raw_configured_transport_tests/inbox.rs"]
mod inbox;
#[path = "native_raw_configured_transport_tests/channels.rs"]
mod channels;
#[path = "native_raw_configured_transport_tests/secretary.rs"]
mod secretary;
#[path = "native_raw_configured_transport_tests/primary_actions.rs"]
mod primary_actions;
#[path = "native_raw_configured_transport_tests/direct_rest.rs"]
mod direct_rest;
#[path = "native_raw_configured_transport_tests/search.rs"]
mod search;
#[path = "native_raw_configured_transport_tests/profile_shares.rs"]
mod profile_shares;
#[path = "native_raw_configured_transport_tests/direct_webhook_status.rs"]
mod direct_webhook_status;

#[path = "native_raw_configured_transport_tests/diagnostic.rs"]
mod diagnostic;

#[path = "native_raw_configured_transport_tests/source_upload_status.rs"]
mod source_upload_status;

#[path = "native_raw_configured_transport_tests/personal_tokens.rs"]
mod personal_tokens;
