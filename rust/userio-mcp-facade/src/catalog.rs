//! Generic semantic MCP tools. Each tool needs exactly one contract operation;
//! a tool is offered only for accounts where that operation has one permitted
//! carrier. Pure: argument checks build the contract `input`, nothing else.

use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Read,
    Send,
    Status,
}

pub struct Tool {
    pub name: &'static str,
    pub operation: &'static str,
    pub kind: Kind,
    pub description: &'static str,
}

pub const ACCOUNTS: &str = "accounts";
pub const READBACK: &str = "reconcile";

pub const TOOLS: &[Tool] = &[
    Tool { name: "read_chat", operation: "channels.read", kind: Kind::Read,
           description: "Read one chat (chat_id) or one message (message_id) of an exact account." },
    Tool { name: "read_history", operation: "history", kind: Kind::Read,
           description: "Read stored message history of a conversation, newest page first." },
    Tool { name: "send_text", operation: "reply", kind: Kind::Send,
           description: "Send plain text once under a stable request_id; a lost answer is read back, never resent." },
    Tool { name: "send_status", operation: READBACK, kind: Kind::Status,
           description: "Read back what became of an earlier send by its request_id." },
];

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

fn prop(desc: &str) -> Value {
    json!({"type":"string","minLength":1,"description":desc})
}

fn schema(tool: &Tool, accounts: &[&str]) -> Value {
    let mut p = Map::new();
    p.insert("account_ref".into(), json!({"type":"string","enum":accounts,
        "description":"Exact configured account; no other account is tried."}));
    let required: &[&str] = match tool.name {
        "read_chat" => {
            p.insert("chat_id".into(), prop("Chat to read (or give message_id)."));
            p.insert("message_id".into(), prop("Message to read (or give chat_id)."));
            &["account_ref"]
        }
        "read_history" => {
            p.insert("conversation_id".into(), prop("Conversation of the account."));
            p.insert("limit".into(), json!({"type":"integer","minimum":1,"maximum":100,"default":50}));
            p.insert("cursor".into(), json!({"type":"string","default":"",
                "description":"Opaque continuation from next_cursor."}));
            &["account_ref", "conversation_id"]
        }
        "send_text" => {
            p.insert("request_id".into(), prop("Stable id of this one send; reuse it, never a new one, to ask again."));
            p.insert("conversation_id".into(), prop("Conversation to answer in."));
            p.insert("peer_ref".into(), prop("Recipient of that conversation."));
            p.insert("text".into(), prop("Plain text."));
            &["account_ref", "request_id", "conversation_id", "peer_ref", "text"]
        }
        _ => {
            p.insert("request_id".into(), prop("request_id of the earlier send."));
            p.insert("peer_ref".into(), prop("Recipient of that send."));
            p.insert("conversation_id".into(), prop("Conversation of that send (optional)."));
            &["account_ref", "request_id", "peer_ref"]
        }
    };
    json!({"type":"object","properties":p,"required":required,"additionalProperties":false})
}

pub fn accounts_tool() -> Value {
    json!({"name":ACCOUNTS,
           "description":"List configured accounts and the operations each can carry now.",
           "inputSchema":{"type":"object","properties":{},"additionalProperties":false}})
}

/// MCP tool entry for `tool` limited to `accounts`; `None` when no account can carry it.
pub fn describe(tool: &Tool, accounts: &[&str]) -> Option<Value> {
    (!accounts.is_empty()).then(|| {
        json!({"name":tool.name,"description":tool.description,"inputSchema":schema(tool, accounts)})
    })
}

fn string(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 4096 => Ok(Some(s.clone())),
        _ => Err(format!("`{key}` must be a non-empty string")),
    }
}

fn need(args: &Value, key: &str) -> Result<String, String> {
    string(args, key)?.ok_or_else(|| format!("`{key}` is required"))
}

pub fn account(args: &Value) -> Result<String, String> {
    need(args, "account_ref")
}

/// The contract `input` for `tool`, or why the arguments are invalid.
pub fn input(tool: &Tool, args: &Value) -> Result<Value, String> {
    match tool.name {
        "read_chat" => match (string(args, "chat_id")?, string(args, "message_id")?) {
            (Some(c), None) => Ok(json!({"chat_id":c})),
            (None, Some(m)) => Ok(json!({"message_id":m})),
            _ => Err("give exactly one of `chat_id` or `message_id`".into()),
        },
        "read_history" => {
            let limit = match args.get("limit") {
                None | Some(Value::Null) => 50,
                Some(v) => v.as_u64().filter(|n| (1..=100).contains(n)).ok_or("`limit` is 1-100")?,
            };
            let cursor = match args.get("cursor") {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(s)) => s.clone(),
                _ => return Err("`cursor` must be a string".into()),
            };
            Ok(json!({"conversation_id":need(args, "conversation_id")?,"limit":limit,"cursor":cursor}))
        }
        "send_text" => Ok(json!({"kind":"draft","conversation_id":need(args, "conversation_id")?,
            "peer_ref":need(args, "peer_ref")?,"text":need(args, "text")?,
            "reply_to":null,"attachments":[]})),
        _ => readback_input(&need(args, "request_id")?, &need(args, "peer_ref")?,
                            string(args, "conversation_id")?),
    }
}

/// Input of the read-only readback for an earlier send.
pub fn readback_input(request_id: &str, peer_ref: &str, conversation: Option<String>) -> Result<Value, String> {
    let mut v = json!({"request_id":request_id,"peer_ref":peer_ref});
    if let Some(c) = conversation {
        v["conversation_id"] = json!(c);
    }
    Ok(v)
}
