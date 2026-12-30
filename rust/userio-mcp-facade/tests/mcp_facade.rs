//! The facade over the real MCP protocol with invented providers.
mod support;

use serde_json::json;
use std::thread;
use std::time::Duration;
use support::{accounts_of, binding, names, refusal, Mcp, Provider, ALL};

#[test]
fn one_provider_offers_only_what_it_can_do() {
    let p = Provider::start("kestrel", "tok-kestrel", &["channels.read"]);
    let mut mcp = Mcp::start(json!({"connectors":[binding(&p, "acct-1", ALL)]}));

    let tools = mcp.tools();
    assert_eq!(names(&tools), ["accounts", "read_chat"]);
    assert_eq!(accounts_of(&tools, "read_chat"), ["acct-1"]);

    let r = mcp.call("read_chat", json!({"account_ref":"acct-1","chat_id":"c-9"}));
    assert_eq!(r["isError"], false, "{r}");
    let s = &r["structuredContent"];
    assert_eq!(s["result"]["chat"]["id"], "c-9");
    assert_eq!(s["result"]["chat"]["messages"][0]["text"], "hello from kestrel");
    let ex = p.executes();
    assert_eq!(ex.len(), 1);
    assert_eq!(ex[0]["version"], 1);
    assert_eq!(ex[0]["account_ref"], "acct-1");
    assert_eq!(ex[0]["operation"], "channels.read");
    assert_eq!(ex[0]["input"], json!({"chat_id":"c-9"}));
    assert_eq!(s["request_id"], ex[0]["request_id"]);

    let a = mcp.call("accounts", json!({}));
    assert_eq!(a["structuredContent"]["accounts"],
               json!([{"account_ref":"acct-1","status":"ready","operations":["channels.read"]}]));
}

#[test]
fn several_providers_with_different_abilities_share_one_program() {
    let full = Provider::start("heron", "tok-heron", ALL);
    let small = Provider::start("vole", "tok-vole", &["channels.read"]);
    let mut mcp = Mcp::start(json!({"connectors":[
        binding(&full, "acct-a", ALL), binding(&small, "acct-b", ALL)]}));

    let tools = mcp.tools();
    assert_eq!(names(&tools), ["accounts", "read_chat", "read_history", "send_status", "send_text"]);
    assert_eq!(accounts_of(&tools, "read_chat"), ["acct-a", "acct-b"]);
    assert_eq!(accounts_of(&tools, "send_text"), ["acct-a"]);
    assert_eq!(accounts_of(&tools, "read_history"), ["acct-a"]);

    let r = mcp.call("read_chat", json!({"account_ref":"acct-b","chat_id":"x"}));
    assert_eq!(r["structuredContent"]["result"]["chat"]["messages"][0]["text"], "hello from vole");
    let h = mcp.call("read_history", json!({"account_ref":"acct-a","conversation_id":"conv-1","limit":5}));
    assert_eq!(h["structuredContent"]["result"]["messages"][0]["text"], "heron");
    assert_eq!(full.executes()[0]["input"], json!({"conversation_id":"conv-1","limit":5,"cursor":""}));

    let send = json!({"account_ref":"acct-b","request_id":"req-1","conversation_id":"conv-1",
                      "peer_ref":"peer-1","text":"hi"});
    assert_eq!(refusal(&mcp.call("send_text", send)), ("unsupported_operation".to_string(), "none".to_string()));
    assert_eq!(small.count("reply"), 0);

    let send = json!({"account_ref":"acct-a","request_id":"req-2","conversation_id":"conv-1",
                      "peer_ref":"peer-1","text":"hi"});
    let r = mcp.call("send_text", send);
    assert_eq!(r["isError"], false, "{r}");
    let s = &r["structuredContent"];
    assert_eq!(s["status"], "sent");
    assert_eq!(s["request_id"], "req-2");
    assert_eq!(s["message_ref"], "heron-1");
    assert_eq!(s["confirmed_by"], "connector");
    assert_eq!(s["readback"]["status"], "sent");
    assert_eq!(s["readback"]["message_ref"], "heron-1");
    let reply: Vec<_> = full.executes().into_iter().filter(|e| e["operation"] == "reply").collect();
    assert_eq!(reply.len(), 1);
    assert_eq!(reply[0]["request_id"], "req-2");
    assert_eq!(reply[0]["account_ref"], "acct-a");
    assert_eq!(reply[0]["input"], json!({"kind":"draft","conversation_id":"conv-1",
        "peer_ref":"peer-1","text":"hi","reply_to":null,"attachments":[]}));
    assert_eq!(small.executes().len(), 1, "only the one read reached the small provider");
}

#[test]
fn a_capability_is_not_a_permission() {
    let p = Provider::start("lynx", "tok-lynx", ALL);
    let mut mcp = Mcp::start(json!({"connectors":[binding(&p, "acct-r", &["channels.read"])]}));
    assert_eq!(names(&mcp.tools()), ["accounts", "read_chat"]);
    let send = json!({"account_ref":"acct-r","request_id":"r","conversation_id":"c",
                      "peer_ref":"p","text":"no"});
    assert_eq!(refusal(&mcp.call("send_text", send)), ("forbidden".to_string(), "none".to_string()));
    assert_eq!(p.executes().len(), 0);
}

#[test]
fn conflicting_routes_fail_closed_and_disjoint_routes_both_work() {
    let one = Provider::start("otter", "tok-otter", &["channels.read", "history"]);
    let two = Provider::start("finch", "tok-finch", &["channels.read"]);
    let mut mcp = Mcp::start(json!({"connectors":[
        binding(&one, "acct-c", ALL), binding(&two, "acct-c", ALL)]}));
    let tools = mcp.tools();
    assert_eq!(names(&tools), ["accounts", "read_history"]);
    let r = mcp.call("read_chat", json!({"account_ref":"acct-c","chat_id":"x"}));
    assert_eq!(refusal(&r), ("ambiguous_route".to_string(), "none".to_string()));
    assert_eq!(one.count("channels.read") + two.count("channels.read"), 0);
    let h = mcp.call("read_history", json!({"account_ref":"acct-c","conversation_id":"q"}));
    assert_eq!(h["structuredContent"]["result"]["messages"][0]["text"], "otter");
    assert_eq!(two.executes().len(), 0);
}

#[test]
fn a_wrong_account_never_reaches_any_provider() {
    let p = Provider::start("ibis", "tok-ibis", ALL);
    let mut mcp = Mcp::start(json!({"connectors":[binding(&p, "acct-mine", ALL)]}));
    for (tool, args) in [
        ("read_chat", json!({"account_ref":"acct-other","chat_id":"x"})),
        ("send_text", json!({"account_ref":"acct-other","request_id":"r","conversation_id":"c",
                             "peer_ref":"p","text":"t"})),
        ("send_status", json!({"account_ref":"acct-other","request_id":"r","peer_ref":"p"})),
    ] {
        assert_eq!(refusal(&mcp.call(tool, args)), ("forbidden".to_string(), "none".to_string()));
    }
    let bad = mcp.call("read_chat", json!({"account_ref":"acct-mine","chat_id":"x","message_id":"y"}));
    assert_eq!(refusal(&bad), ("invalid_request".to_string(), "none".to_string()));
    assert_eq!(p.executes().len(), 0);
}

#[test]
fn a_lost_answer_is_read_back_and_not_sent_again() {
    let p = Provider::losing_send_answers("wren", "tok-wren", ALL);
    let mut mcp = Mcp::start(json!({"timeout_ms":400,"connectors":[binding(&p, "acct-l", ALL)]}));
    let send = json!({"account_ref":"acct-l","request_id":"once-1","conversation_id":"c",
                      "peer_ref":"peer-7","text":"only once"});
    let r = mcp.call("send_text", send);
    assert_eq!(r["isError"], false, "{r}");
    let s = &r["structuredContent"];
    assert_eq!(s["status"], "sent");
    assert_eq!(s["confirmed_by"], "readback");
    assert_eq!(s["message_ref"], "wren-1");
    assert_eq!(s["resent"], false);
    thread::sleep(Duration::from_millis(1800));
    assert_eq!(p.count("reply"), 1, "the text went out exactly once");
    let rc: Vec<_> = p.executes().into_iter().filter(|e| e["operation"] == "reconcile").collect();
    assert_eq!(rc[0]["input"]["request_id"], "once-1");
    assert_eq!(rc[0]["input"]["peer_ref"], "peer-7");
    assert_eq!(rc[0]["account_ref"], "acct-l");

    let st = mcp.call("send_status", json!({"account_ref":"acct-l","request_id":"once-1","peer_ref":"peer-7"}));
    assert_eq!(st["structuredContent"]["readback"]["status"], "sent");
    let none = mcp.call("send_status", json!({"account_ref":"acct-l","request_id":"never","peer_ref":"peer-7"}));
    assert_eq!(none["structuredContent"]["readback"]["status"], "absent");
    assert_eq!(p.count("reply"), 1);
}

#[test]
fn without_readback_a_lost_answer_stays_unknown_and_is_not_resent() {
    let p = Provider::losing_send_answers("moth", "tok-moth", &["reply"]);
    let mut mcp = Mcp::start(json!({"timeout_ms":400,"connectors":[binding(&p, "acct-u", ALL)]}));
    let send = json!({"account_ref":"acct-u","request_id":"u-1","conversation_id":"c",
                      "peer_ref":"p","text":"t"});
    let r = mcp.call("send_text", send);
    assert_eq!(refusal(&r), ("unknown".to_string(), "unknown".to_string()));
    assert_eq!(r["structuredContent"]["resent"], false);
    thread::sleep(Duration::from_millis(1800));
    assert_eq!(p.count("reply"), 1);
}

#[test]
fn an_unreachable_or_refusing_connector_shows_nothing() {
    let good = Provider::start("pika", "tok-pika", &["channels.read"]);
    let other = Provider::start("newt", "tok-newt", ALL);
    let mut wrong = binding(&other, "acct-w", ALL);
    wrong["token"] = json!("not-the-token");
    let mut mcp = Mcp::start(json!({"connectors":[binding(&good, "acct-g", ALL), wrong]}));
    let tools = mcp.tools();
    assert_eq!(names(&tools), ["accounts", "read_chat"]);
    assert_eq!(accounts_of(&tools, "read_chat"), ["acct-g"]);
    let r = mcp.call("read_chat", json!({"account_ref":"acct-w","chat_id":"x"}));
    assert_eq!(refusal(&r), ("unavailable".to_string(), "none".to_string()));
    let a = mcp.call("accounts", json!({}));
    assert_eq!(a["structuredContent"]["accounts"][1],
               json!({"account_ref":"acct-w","status":"unavailable","operations":[]}));
    assert_eq!(other.executes().len(), 0);
}

#[test]
fn one_interactive_tool_routes_send_readback_and_taps_without_resending() {
    let op = "message.buttons";
    let p = Provider::losing_send_answers("swift", "tok-swift", &[op]);
    let mut mcp = Mcp::start(json!({"timeout_ms":400,"connectors":[
        binding(&p, "acct-ui", &[op]), binding(&p, "acct-read", &[])]}));
    assert_eq!(names(&mcp.tools()), ["accounts", "message_buttons"]);
    assert_eq!(accounts_of(&mcp.tools(), "message_buttons"), ["acct-ui"]);

    let mut send = json!({"account_ref":"acct-read","mode":"send","chat_id":"isolated",
        "request_id":"one","text":"Reminder","buttons":[{"id":"done","text":"Done"},{"id":"later","text":"Later"}]});
    assert_eq!(refusal(&mcp.call("message_buttons", send.clone())), ("forbidden".into(), "none".into()));
    assert_eq!(p.count(op), 0);
    send["account_ref"] = json!("acct-ui");
    let r = mcp.call("message_buttons", send);
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(r["structuredContent"]["result"]["message_ref"], "swift-1");

    let poll = mcp.call("message_buttons", json!({"account_ref":"acct-ui","mode":"poll","chat_id":"isolated"}));
    assert_eq!(poll["structuredContent"]["result"]["events"][0]["button_id"], "done");
    assert_eq!(poll["structuredContent"]["result"]["next_cursor"], 1);

    let ex = p.executes();
    assert_eq!(ex.len(), 3);
    assert_eq!(ex[0]["input"]["mode"], "send");
    assert_eq!(ex[0]["input"]["buttons"].as_array().unwrap().len(), 2);
    assert_eq!(ex[1]["input"], json!({"mode":"status","chat_id":"isolated"}));
    assert_eq!(ex[1]["request_id"], ex[0]["request_id"]);
    assert_eq!(ex[2]["input"], json!({"mode":"poll","chat_id":"isolated","cursor":0}));
}


#[test]
fn incomplete_button_send_confirmation_reads_status_before_success() {
    let op = "message.buttons";
    let p = Provider::start("swift", "tok-swift", &[op]);
    let mut mcp = Mcp::start(json!({"timeout_ms":400,"connectors":[binding(&p, "acct-ui", &[op])]}));
    let r = mcp.call("message_buttons", json!({"account_ref":"acct-ui","mode":"send",
        "chat_id":"isolated","request_id":"bad-peer","text":"Reminder",
        "buttons":[{"id":"done","text":"Done"}]}));
    assert_eq!(r["isError"], false, "status confirms the send: {r}");
    assert_eq!(r["structuredContent"]["result"]["peer_ref"], "peer-buttons");
    let calls = p.executes();
    assert_eq!(calls.iter().filter(|c| c["input"]["mode"] == "send").count(), 1);
    assert_eq!(calls.iter().filter(|c| c["input"]["mode"] == "status").count(), 1);
}
