//! Test harness: invented connectors speaking the v1 HTTP/JSON contract and
//! an MCP client that drives the facade binary over stdio JSON-RPC.
#![allow(dead_code)]

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

struct State {
    label: String,
    token: String,
    caps: Vec<String>,
    lose_send_answers: bool,
    executes: Mutex<Vec<Value>>,
    sent: Mutex<HashMap<String, String>>,
}

/// A synthetic provider the facade has never heard of.
pub struct Provider {
    pub url: String,
    pub token: String,
    state: Arc<State>,
}

impl Provider {
    pub fn start(label: &str, token: &str, caps: &[&str]) -> Provider {
        Self::spawn(label, token, caps, false)
    }

    /// Accepts the send, then answers only after the facade gave up waiting.
    pub fn losing_send_answers(label: &str, token: &str, caps: &[&str]) -> Provider {
        Self::spawn(label, token, caps, true)
    }

    fn spawn(label: &str, token: &str, caps: &[&str], lose: bool) -> Provider {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").expect("bind"));
        let port = server.server_addr().to_ip().expect("ip").port();
        let state = Arc::new(State {
            label: label.into(),
            token: token.into(),
            caps: caps.iter().map(|c| c.to_string()).collect(),
            lose_send_answers: lose,
            executes: Mutex::new(Vec::new()),
            sent: Mutex::new(HashMap::new()),
        });
        let st = state.clone();
        thread::spawn(move || {
            for rq in server.incoming_requests() {
                let st = st.clone();
                thread::spawn(move || serve(&st, rq));
            }
        });
        Provider { url: format!("http://127.0.0.1:{port}"), token: token.into(), state }
    }

    pub fn executes(&self) -> Vec<Value> {
        self.state.executes.lock().unwrap().clone()
    }

    pub fn count(&self, op: &str) -> usize {
        self.executes().iter().filter(|e| e["operation"] == op).count()
    }
}

fn serve(st: &State, mut rq: tiny_http::Request) {
    let auth = rq
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .map(|h| h.value.as_str().to_string());
    if auth.as_deref() != Some(format!("Bearer {}", st.token).as_str()) {
        let _ = rq.respond(tiny_http::Response::from_string("{}").with_status_code(401));
        return;
    }
    let mut body = String::new();
    let _ = rq.as_reader().read_to_string(&mut body);
    let (method, url) = (rq.method().as_str().to_string(), rq.url().to_string());
    let answer = match (method.as_str(), url.as_str()) {
        ("GET", "/v1/capabilities") => json!({"version":1,"capabilities":st.caps}),
        ("POST", "/v1/execute") => {
            let req: Value = serde_json::from_str(&body).expect("json");
            st.executes.lock().unwrap().push(req.clone());
            let answer = execute(st, &req);
            if st.lose_send_answers && (req["operation"] == "reply" ||
                (req["operation"] == "message.buttons" && req["input"]["mode"] == "send")) {
                thread::sleep(Duration::from_millis(1500));
            }
            answer
        }
        _ => {
            let _ = rq.respond(tiny_http::Response::from_string("{}").with_status_code(404));
            return;
        }
    };
    let _ = rq.respond(tiny_http::Response::from_string(answer.to_string()));
}

fn execute(st: &State, req: &Value) -> Value {
    let rid = req["request_id"].clone();
    let op = req["operation"].as_str().unwrap_or("");
    let input = &req["input"];
    if !st.caps.iter().any(|c| c == op) {
        return json!({"version":1,"request_id":rid,"ok":false,
                      "error":{"code":"unsupported_operation","effect":"none"}});
    }
    let ok = |result: Value| json!({"version":1,"request_id":rid,"ok":true,"result":result});
    match op {
        "channels.read" => ok(json!({"chat":{"id":input["chat_id"],
            "messages":[{"id":"m1","text":format!("hello from {}", st.label)}]}})),
        "history" => ok(json!({"schema":"userio.messenger.v1","account_ref":req["account_ref"],
            "conversation_id":input["conversation_id"],"messages":[{"id":"h1","text":st.label}],
            "next_cursor":null,"partial":false,"fresh":false,"mode":"stored","more_stored":false})),
        "reply" => {
            let mut sent = st.sent.lock().unwrap();
            let n = sent.len() + 1;
            let mref = sent
                .entry(rid.as_str().unwrap_or("").to_string())
                .or_insert_with(|| format!("{}-{n}", st.label))
                .clone();
            ok(json!({"status":"sent","peer_ref":input["peer_ref"],"message_ref":mref}))
        }
        "message.buttons" => {
            match input["mode"].as_str() {
                Some("send") | Some("status") => {
                    let mut sent = st.sent.lock().unwrap();
                    let key = rid.as_str().unwrap_or_default();
                    if input["mode"] == "send" {
                        sent.entry(key.into()).or_insert_with(||format!("{}-1",st.label));
                    }
                    match sent.get(key) {
                        Some(m) => {
                            let mut result = json!({"status":"sent","chat_id":input["chat_id"],"request_id":rid,"message_ref":m});
                            if key != "bad-peer" || input["mode"] == "status" {
                                result["peer_ref"] = json!("peer-buttons");
                            }
                            ok(result)
                        },
                        None => ok(json!({"status":"not_sent","chat_id":input["chat_id"],"request_id":rid})),
                    }
                }
                _ => ok(json!({"chat_id":input["chat_id"],"next_cursor":1,
                    "events":[{"event_id":"tap-1","request_id":"one","button_id":"done"}]})),
            }
        }
        "reconcile" => {
            let key = input["request_id"].as_str().unwrap_or("");
            match st.sent.lock().unwrap().get(key) {
                Some(m) => ok(json!({"status":"sent","peer_ref":input["peer_ref"],"message_ref":m})),
                None => ok(json!({"status":"absent","peer_ref":input["peer_ref"]})),
            }
        }
        _ => json!({"version":1,"request_id":rid,"ok":false,
                    "error":{"code":"invalid_request","effect":"none"}}),
    }
}

/// One configured connector entry for the facade (token moved into a file by `Mcp::start`).
pub fn binding(p: &Provider, account: &str, allow: &[&str]) -> Value {
    json!({"account_ref":account,"url":p.url,"token":p.token,"allow":allow})
}

pub const ALL: &[&str] = &["channels.read", "history", "reply", "reconcile"];

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch() -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("uio-mcp-facade-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Real MCP client over the facade's stdio.
pub struct Mcp {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    next: u64,
}

impl Mcp {
    pub fn start(mut config: Value) -> Mcp {
        let dir = scratch();
        for (i, c) in config["connectors"].as_array_mut().unwrap().iter_mut().enumerate() {
            let token = c.as_object_mut().unwrap().remove("token").unwrap();
            let path = dir.join(format!("token-{i}"));
            std::fs::write(&path, format!("{}\n", token.as_str().unwrap())).unwrap();
            c["token_file"] = json!(path.to_str().unwrap());
        }
        let cfg = dir.join("facade.json");
        std::fs::write(&cfg, config.to_string()).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_userio-mcp-facade"))
            .arg("--config")
            .arg(&cfg)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn facade");
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut mcp = Mcp { child, stdin, out, next: 1 };
        let init = mcp.request("initialize", json!({"protocolVersion":"2025-06-18",
            "capabilities":{},"clientInfo":{"name":"test","version":"0"}}));
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(init["result"]["capabilities"]["tools"].is_object());
        mcp.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        mcp
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        let mut line = String::new();
        self.out.read_line(&mut line).expect("read");
        let resp: Value = serde_json::from_str(&line).expect("facade answered JSON");
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], id);
        resp
    }

    pub fn tools(&mut self) -> Vec<Value> {
        self.request("tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone()
    }

    pub fn call(&mut self, name: &str, args: Value) -> Value {
        let r = self.request("tools/call", json!({"name":name,"arguments":args}))["result"].clone();
        let text: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(text, r["structuredContent"], "text and structured content agree");
        r
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn names(tools: &[Value]) -> Vec<String> {
    let mut v: Vec<String> = tools.iter().map(|t| t["name"].as_str().unwrap().into()).collect();
    v.sort();
    v
}

pub fn accounts_of(tools: &[Value], name: &str) -> Vec<String> {
    let t = tools.iter().find(|t| t["name"] == name).expect("tool offered");
    let mut v: Vec<String> = t["inputSchema"]["properties"]["account_ref"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().into())
        .collect();
    v.sort();
    v
}

pub fn refusal(r: &Value) -> (String, String) {
    assert_eq!(r["isError"], true, "{r}");
    let e = &r["structuredContent"]["error"];
    (e["code"].as_str().unwrap().into(), e["effect"].as_str().unwrap().into())
}
