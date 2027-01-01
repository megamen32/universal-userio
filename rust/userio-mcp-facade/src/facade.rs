//! Tool calls: discover the exact account's connectors, route through the pure
//! core, dispatch once, and report the contract's structured evidence.

use crate::catalog::{self, Kind, Tool, READBACK};
use crate::config::Config;
use crate::http;
use crate::outcome::{self, Outcome, Wire};
use crate::routing::{self, Route, Seen};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Facade {
    pub cfg: Config,
    seq: AtomicU64,
}

/// Structured tool result plus whether MCP should flag it as an error.
pub struct Reply {
    pub body: Value,
    pub is_error: bool,
}

fn refusal(base: Value, code: &str, effect: &str) -> Reply {
    let mut body = base;
    body["ok"] = json!(false);
    body["error"] = json!({"code":code,"effect":effect});
    Reply { body, is_error: true }
}

impl Facade {
    pub fn new(cfg: Config) -> Facade {
        Facade { cfg, seq: AtomicU64::new(0) }
    }

    fn seen<'a>(&'a self, account: &str) -> Vec<Seen<'a>> {
        self.cfg
            .bindings_of(account)
            .into_iter()
            .map(|b| Seen { binding: b, caps: http::discover(b, self.cfg.timeout_ms) })
            .collect()
    }

    fn fresh_id(&self) -> String {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let n = self.seq.fetch_add(1, Ordering::SeqCst);
        format!("mcp-{}-{nanos:x}-{n}", std::process::id())
    }

    fn exec(&self, seen: &[Seen], i: usize, rid: &str, account: &str, op: &str, input: Value) -> Wire {
        let req = json!({"version":1,"request_id":rid,"operation":op,"account_ref":account,"input":input});
        http::execute(seen[i].binding, self.cfg.timeout_ms, &req)
    }

    /// MCP tool list for the current discovery.
    pub fn tools(&self) -> Vec<Value> {
        let views: Vec<(&str, Vec<Seen>)> =
            self.cfg.accounts().into_iter().map(|a| (a, self.seen(a))).collect();
        let offered = catalog::TOOLS.iter().filter_map(|t| {
            let accounts: Vec<&str> = views
                .iter()
                .filter(|(_, s)| matches!(routing::route(s, t.operation), Route::One(_)))
                .map(|(a, _)| *a)
                .collect();
            catalog::describe(t, &accounts)
        });
        std::iter::once(catalog::accounts_tool()).chain(offered).collect()
    }

    pub fn accounts(&self) -> Reply {
        let list: Vec<Value> = self
            .cfg
            .accounts()
            .into_iter()
            .map(|a| {
                let (status, ops) = routing::account_view(&self.seen(a));
                json!({"account_ref":a,"status":status,"operations":ops})
            })
            .collect();
        Reply { body: json!({"ok":true,"accounts":list}), is_error: false }
    }

    pub fn call(&self, tool: &Tool, args: &Value) -> Reply {
        let base = json!({"operation":tool.operation,"account_ref":args.get("account_ref")});
        let (account, input) = match catalog::account(args).and_then(|a| Ok((a, catalog::input(tool, args)?))) {
            Ok(v) => v,
            Err(why) => {
                let mut r = refusal(base, "invalid_request", "none");
                r.body["error"]["message"] = json!(why);
                return r;
            }
        };
        let seen = self.seen(&account);
        let i = match routing::route(&seen, tool.operation) {
            Route::One(i) => i,
            other => return refusal(base, other.code(), "none"),
        };
        match tool.kind {
            Kind::Read => self.read(&seen, i, &account, tool.operation, input, base),
            Kind::Buttons => self.buttons(&seen, i, &account, args, input, base),
            Kind::Send => self.send(&seen, i, &account, args, input, base),
            Kind::Status => {
                let rid = args["request_id"].as_str().unwrap_or_default();
                let peer = args["peer_ref"].as_str().unwrap_or_default();
                let mut body = base;
                body["request_id"] = json!(rid);
                match self.readback(&seen, i, &account, rid, peer, input) {
                    Some(rb) => {
                        body["ok"] = json!(true);
                        body["readback"] = rb;
                        Reply { body, is_error: false }
                    }
                    None => refusal(body, "unknown", "none"),
                }
            }
        }
    }

    fn read(&self, seen: &[Seen], i: usize, account: &str, op: &str, input: Value, base: Value) -> Reply {
        let rid = self.fresh_id();
        let mut body = base;
        body["request_id"] = json!(rid);
        match outcome::read(&self.exec(seen, i, &rid, account, op, input), &rid) {
            Outcome::Done(result) => {
                body["ok"] = json!(true);
                body["result"] = result;
                Reply { body, is_error: false }
            }
            Outcome::Refused(code) => refusal(body, &code, "none"),
            Outcome::Unknown => refusal(body, "unknown", "none"),
        }
    }

    fn buttons(&self, seen: &[Seen], i: usize, account: &str, args: &Value, input: Value, mut body: Value) -> Reply {
        let mode = input["mode"].as_str().unwrap_or_default();
        let chat = &input["chat_id"];
        let rid = args["request_id"].as_str().map(str::to_owned).unwrap_or_else(||self.fresh_id());
        body["request_id"] = json!(rid);
        let valid = |result: &Value| {
            &result["chat_id"] == chat && match mode {
                "poll" => result["events"].is_array() && result["next_cursor"].as_i64().is_some(),
                "status" if result["status"] == "not_sent" => result["request_id"] == rid,
                _ => result["status"] == "sent" && result["request_id"] == rid &&
                    result["peer_ref"].as_str().is_some_and(|id| !id.is_empty()) &&
                    result["message_ref"].as_str().is_some_and(|id| !id.is_empty()),
            }
        };
        let unpack = |wire| {
            let answer = if mode == "send" {
                match &wire {
                    outcome::Wire::NotSent => Outcome::Refused("unavailable".into()),
                    _ => outcome::send(&wire, &rid, ""),
                }
            } else { outcome::read(&wire, &rid) };
            match answer {
                Outcome::Done(result) if !valid(&result) => Outcome::Unknown,
                other => other,
            }
        };
        let first = unpack(self.exec(seen,i,&rid,account,catalog::BUTTONS,input.clone()));
        let result = if mode == "send" && first == Outcome::Unknown {
            body["resent"] = json!(false);
            match unpack(self.exec(seen,i,&rid,account,catalog::BUTTONS,json!({"mode":"status","chat_id":chat}))) {
                result @ Outcome::Done(_) => result,
                _ => Outcome::Unknown,
            }
        } else { first };
        match result {
            Outcome::Done(result) => {
                body["ok"] = json!(true);
                body["result"] = result;
                Reply { body, is_error:false }
            }
            Outcome::Refused(code) => refusal(body,&code,"none"),
            Outcome::Unknown => refusal(body,"unknown",if mode == "send" {"unknown"} else {"none"}),
        }
    }

    /// Readback through the account's single permitted `reconcile` carrier.
    fn readback(&self, seen: &[Seen], i: usize, account: &str, rid: &str, peer: &str, input: Value) -> Option<Value> {
        let own = format!("{rid}:readback:{}", self.fresh_id());
        outcome::readback(&self.exec(seen, i, &own, account, READBACK, input), &own, peer)
    }

    fn send(&self, seen: &[Seen], i: usize, account: &str, args: &Value, input: Value, base: Value) -> Reply {
        let rid = args["request_id"].as_str().unwrap_or_default().to_string();
        let peer = args["peer_ref"].as_str().unwrap_or_default().to_string();
        let mut body = base;
        body["request_id"] = json!(rid);
        body["peer_ref"] = json!(peer);
        body["resent"] = json!(false);
        let first = outcome::send(&self.exec(seen, i, &rid, account, "reply", input), &rid, &peer);
        if let Outcome::Refused(code) = &first {
            return refusal(body, code, "none");
        }
        let conversation = args["conversation_id"].as_str().map(str::to_string);
        let rb = match routing::route(seen, READBACK) {
            Route::One(j) => catalog::readback_input(&rid, &peer, conversation)
                .ok()
                .and_then(|inp| self.readback(seen, j, account, &rid, &peer, inp)),
            _ => None,
        };
        body["readback"] = rb.clone().unwrap_or(Value::Null);
        let rb_sent = rb.as_ref().filter(|r| r["status"] == "sent");
        match (first, rb_sent) {
            (Outcome::Done(r), _) => {
                body["ok"] = json!(true);
                body["status"] = json!("sent");
                body["message_ref"] = r["message_ref"].clone();
                body["confirmed_by"] = json!("connector");
                Reply { body, is_error: false }
            }
            (_, Some(r)) => {
                body["ok"] = json!(true);
                body["status"] = json!("sent");
                body["message_ref"] = r["message_ref"].clone();
                body["confirmed_by"] = json!("readback");
                Reply { body, is_error: false }
            }
            _ if rb.as_ref().map_or(false, |r| r["status"] == "absent") => {
                body["status"] = json!("not_sent");
                refusal(body, "not_sent", "none")
            }
            _ => {
                body["status"] = json!("unknown");
                refusal(body, "unknown", "unknown")
            }
        }
    }
}
