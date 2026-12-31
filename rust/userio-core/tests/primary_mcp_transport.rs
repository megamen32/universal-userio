use serde_json::json;
use userio_core::primary_mcp_transport::{observe_frame, FrameError, FrameHeaders};

fn headers<'a>(origin: Option<&'a str>, version: Option<&'a str>) -> FrameHeaders<'a> {
    FrameHeaders {
        origin,
        version,
        content_type: Some("Application/JSON; charset=utf-8"),
        method: Some("tools/call"),
        name: Some("userio.workspace.policy.get"),
        proxy_allowed: false,
    }
}

fn frame(h: FrameHeaders<'_>, body: serde_json::Value) -> Result<serde_json::Value, FrameError> {
    let bytes = serde_json::to_vec(&body).unwrap();
    observe_frame("https://owned.invalid:443", h, bytes.len() as u64, &bytes)
}

fn ordinary() -> serde_json::Value {
    json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"userio.workspace.policy.get","arguments":{}}})
}

#[test]
fn exact_origin_and_legacy_frame() {
    let req = ordinary();
    for origin in [
        None,
        Some("https://OWNED.invalid:443/"),
        Some("https://owned.invalid:443"),
    ] {
        assert_eq!(
            frame(headers(origin, Some("2025-06-18")), req.clone()),
            Ok(req.clone())
        );
    }
    for origin in [
        "https://foreign.invalid:443",
        "http://owned.invalid:443",
        "https://owned.invalid",
        "https://user@owned.invalid:443",
        "https://owned.invalid:443/x",
        "https://owned.invalid:443/?a=1",
        "https://owned.invalid:443/#x",
    ] {
        assert_eq!(
            frame(headers(Some(origin), None), req.clone()),
            Err(FrameError::Origin)
        );
    }
    let mut h = headers(None, None);
    h.proxy_allowed = true;
    assert_eq!(frame(h, req), Err(FrameError::Proxy));
}

#[test]
fn modern_header_injection_and_exact_mismatch() {
    let modern = "2026-07-28";
    let req = ordinary();
    let normalized = frame(headers(None, Some(modern)), req.clone()).unwrap();
    assert_eq!(
        normalized["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"],
        modern
    );
    assert_eq!(
        normalized["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"],
        json!({})
    );
    assert!(req["params"].get("_meta").is_none());
    let mut wrong = headers(None, Some(modern));
    wrong.name = Some("other");
    assert_eq!(frame(wrong, req.clone()), Err(FrameError::Name));
    wrong = headers(None, Some(modern));
    wrong.method = Some("resources/read");
    assert_eq!(frame(wrong, req.clone()), Err(FrameError::Method));
    wrong = headers(None, Some(modern));
    wrong.content_type = Some("text/plain");
    assert_eq!(frame(wrong, req.clone()), Err(FrameError::ContentType));
    let mut req = req;
    req["params"]["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":"2025-06-18"});
    assert_eq!(
        frame(headers(None, Some(modern)), req),
        Err(FrameError::Version)
    );
}

#[test]
fn malformed_frame_never_produces_normalized_request() {
    let h = || headers(None, None);
    assert_eq!(
        observe_frame("https://owned.invalid:443", h(), 5, b"{}"),
        Err(FrameError::BodyLength)
    );
    assert_eq!(
        observe_frame("https://owned.invalid:443", h(), 2, b"{?"),
        Err(FrameError::Json)
    );
    assert_eq!(frame(h(), json!([])), Err(FrameError::Envelope));
    assert_eq!(
        frame(h(), json!({"jsonrpc":"2.0","method":"tools/call"})),
        Err(FrameError::Envelope)
    );
    let mut req = ordinary();
    req["params"] = json!([]);
    assert_eq!(frame(h(), req), Err(FrameError::Envelope));
}
