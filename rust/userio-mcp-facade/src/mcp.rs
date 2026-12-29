//! MCP over stdio: newline-delimited JSON-RPC 2.0.

use crate::catalog;
use crate::facade::{Facade, Reply};
use serde_json::{json, Value};

const PROTOCOL: &str = "2025-06-18";

fn ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

fn fail(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn tool_result(r: Reply) -> Value {
    json!({"content":[{"type":"text","text":r.body.to_string()}],
           "structuredContent":r.body,"isError":r.is_error})
}

/// Answer one incoming message; notifications get no answer.
pub fn handle(f: &Facade, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let answer = match msg["method"].as_str().unwrap_or("") {
        "initialize" => {
            let version = params["protocolVersion"].as_str().unwrap_or(PROTOCOL);
            ok(&id, json!({"protocolVersion":version,
                "capabilities":{"tools":{"listChanged":false}},
                "serverInfo":{"name":"userio-mcp-facade","version":env!("CARGO_PKG_VERSION")}}))
        }
        "ping" => ok(&id, json!({})),
        "tools/list" => ok(&id, json!({"tools":f.tools()})),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if name == catalog::ACCOUNTS {
                ok(&id, tool_result(f.accounts()))
            } else {
                match catalog::find(name) {
                    Some(tool) => ok(&id, tool_result(f.call(tool, &args))),
                    None => fail(&id, -32602, "unknown tool"),
                }
            }
        }
        _ => fail(&id, -32601, "method not found"),
    };
    Some(answer)
}

/// Answer one raw line.
pub fn handle_line(f: &Facade, line: &str) -> Option<Value> {
    match serde_json::from_str::<Value>(line) {
        Ok(msg) => handle(f, &msg),
        Err(_) => Some(fail(&Value::Null, -32700, "parse error")),
    }
}
