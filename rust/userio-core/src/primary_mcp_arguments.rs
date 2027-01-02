//! Pure normalized argument subset for existing reviewed MCP read descriptors.
//! No credential, authority, transport proof, or invocation.
use crate::restricted_route_policy::mcp_read_catalog::LEGACY_DESCRIPTORS;
use crate::{observe_stored_mcp_refusal, RestrictionRefusalObservation, StoredRestrictionScope};
use serde_json::{json, Map, Value};

// Additional exact legacy descriptors. The actual admitted runtime separately selects which can be advertised.
const EXTRA: &str = r#"[{"name":"fetch","description":"Fetch the exact automatically eligible message returned by search.","inputSchema":{"type":"object","properties":{"id":{"type":"string","minLength":1,"maxLength":2048}},"required":["id"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.messenger.history","description":"Read a bounded stored account history page.","inputSchema":{"type":"object","properties":{"account_ref":{"type":"string"},"conversation_id":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":100},"cursor":{"type":"string","maxLength":1024},"refresh":{"type":"boolean","default":false}},"required":["account_ref","conversation_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.accounts.add","description":"Get a credential-free self-service account onboarding link.","inputSchema":{"type":"object","properties":{"provider":{"type":"string","enum":["telegram","whatsapp","max","vk","vk-personal","vk-community","gmail","yandex","mail","email","imap","matrix","sms","phone","calls","dion","chatgpt"]}},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.contacts.resolve","description":"Resolve a contact identifier using the selected account.","inputSchema":{"type":"object","properties":{"account_ref":{"type":"string","maxLength":128},"identifier":{"type":"string","minLength":1,"maxLength":256}},"required":["account_ref","identifier"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.workspace.claim_log","description":"Read the durable claim status and attempt log for one inbound event.","inputSchema":{"type":"object","properties":{"event_seq":{"type":"integer","minimum":1}},"required":["event_seq"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.workspace.exclusions.list","description":"List chats excluded from all automatic workspace claims.","inputSchema":{"type":"object","properties":{},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.workspace.triage.get","description":"Read this user's importance-triage thresholds.","inputSchema":{"type":"object","properties":{},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.workspace.poll","description":"Poll durable inbound events after a user-scoped cursor without marking messages seen.","inputSchema":{"type":"object","properties":{"after":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":100}},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.profile_share.list","description":"List grants involving this profile.","inputSchema":{"type":"object","properties":{},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.profile_share.audit","description":"Read an owned grant's audit trail.","inputSchema":{"type":"object","properties":{"share_id":{"type":"string"}},"required":["share_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.diagnostic.get","description":"Read this owned UserIO diagnostic conversation and its actual persisted test messages.","inputSchema":{"type":"object","properties":{"conversation_id":{"type":"string"}},"required":["conversation_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},{"name":"userio.channels.read","description":"Read one user-owned chat or message. Exact stored task-reply matches may include task_reply_association metadata; unresolved replies are never inferred and this metadata grants no send authority. Image attachments are returned as MCP image blocks by default (up to 4 images / 4 MiB); set include_images=false to opt out. Audio bytes are not sent: the result states whether a transcript reached the model.","inputSchema":{"type":"object","properties":{"channel":{"type":"string","enum":["mail","telegram","whatsapp","matrix","vk","sms","chatgpt","max","yandex","dion"]},"chat_id":{"type":"string"},"message_id":{"type":"string"},"before_id":{"type":"integer","minimum":1,"maximum":2147483647},"history_limit":{"type":"integer","minimum":1,"maximum":100},"ignored_chats":{"type":"array","items":{"type":"string"},"maxItems":100},"include_images":{"type":"boolean","default":true}},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}}]"#;

// Exact legacy events descriptor, retained only for an explicitly selected
// admitted SMS stored-read handler. It does not advertise other providers.
const SMS_EVENTS_DESCRIPTOR: &str = r#"{"name":"userio.messenger.events","description":"Poll account-scoped live incoming sources without read ACK. Omit after to initialize at current head without historical dispatch. Persist next_cursor; history/recovery is excluded.","inputSchema":{"type":"object","properties":{"account_ref":{"type":"string"},"after":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":100}},"required":["account_ref"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}}"#;

#[derive(Debug, PartialEq, Eq)]
pub enum ArgumentError {
    Envelope,
    Arguments,
    UnsupportedTool,
    Required(String),
    Type(String),
    Enum(String),
    Restricted(&'static str),
}

fn strip(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

fn channel_alias(value: &str) -> &str {
    let compact: String = value
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '_' | '-' | '\u{1c}'..='\u{1f}'))
        .flat_map(char::to_lowercase)
        .collect();
    match compact.as_str() {
        "telegram" | "тг" | "телеграм" | "телега" => "telegram",
        "whatsapp" | "ватсап" | "вацап" => "whatsapp",
        "mail" | "почта" | "email" => "mail",
        "matrix" | "матрикс" => "matrix",
        "sms" | "смс" => "sms",
        "chatgpt" | "чатгпт" => "chatgpt",
        "max" | "макс" => "max",
        "vk" | "вк" => "vk",
        "dion" | "дион" => "dion",
        "yandex" => "yandex",
        _ => value,
    }
}

fn integer(value: &Value) -> Option<Value> {
    if let Some(n) = value.as_i64() {
        return Some(json!(n));
    }
    if let Some(n) = value.as_u64() {
        return Some(json!(n));
    }
    if let Some(n) = value.as_f64() {
        if n.fract() != 0.0 {
            return None;
        }
        if n >= i64::MIN as f64 && n < 0.0 {
            return Some(json!(n as i64));
        }
        if n >= 0.0 && n < 18_446_744_073_709_551_616.0 {
            return Some(json!(n as u64));
        }
        return None;
    }
    let s = strip(value.as_str()?);
    // Ordinary lossless bounded integer subset. Python arbitrary precision
    // and non-ASCII decimal digit strings remain outside native support.
    let digits = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>()
        .map(|n| json!(n))
        .or_else(|_| s.parse::<u64>().map(|n| json!(n)))
        .ok()
}

fn convert(field: &str, spec: &Value, value: &Value) -> Option<Value> {
    if value.is_null() {
        return Some(Value::Null);
    }
    match spec.get("type")?.as_str()? {
        "integer" => integer(value),
        "boolean" => {
            if let Some(value) = value.as_bool() {
                Some(json!(value))
            } else {
                let value = value.as_str()?;
                if value.eq_ignore_ascii_case("true") {
                    Some(json!(true))
                } else if value.eq_ignore_ascii_case("false") {
                    Some(json!(false))
                } else {
                    None
                }
            }
        }
        "string" => {
            let s = value.as_str()?;
            Some(json!(if field == "channel" {
                channel_alias(s)
            } else {
                s
            }))
        }
        "array" if spec.pointer("/items/type").and_then(Value::as_str) == Some("string") => {
            if let Some(s) = value.as_str() {
                return Some(json!([s]));
            }
            value
                .as_array()
                .filter(|items| items.iter().all(Value::is_string))
                .map(|_| value.clone())
        }
        _ => None,
    }
}

/// The exact known primary tools/call descriptor subset. Returns normalized
/// top-level arguments and sorted ignored field names (legacy readOnlyHint).
/// Legacy normalizer does not materialize defaults or enforce bounds here;
/// each actual tool's handler still owns those checks. `scope` is negative-
/// only metadata and must be obtained independently, never from request data.
/// Successful normalization is not evidence that the tool may be called.
pub fn normalize_tool_call(
    request: &Value,
    scope: StoredRestrictionScope,
) -> Result<(Value, Vec<String>), ArgumentError> {
    let normalized = normalize_read_tool_call_arguments(request)?;
    let name = request
        .pointer("/params/name")
        .and_then(Value::as_str)
        .ok_or(ArgumentError::Envelope)?;
    if let RestrictionRefusalObservation::Refused(error) = observe_stored_mcp_refusal(scope, name) {
        return Err(ArgumentError::Restricted(error));
    }
    Ok(normalized)
}

/// Exact reviewed read descriptor; no principal selection or permission.
pub fn reviewed_read_tool_descriptor(name: &str) -> Result<Value, ArgumentError> {
    use ArgumentError::UnsupportedTool;
    let descriptors: Vec<Value> =
        serde_json::from_str(LEGACY_DESCRIPTORS).map_err(|_| UnsupportedTool)?;
    let extra: Vec<Value> = serde_json::from_str(EXTRA).map_err(|_| UnsupportedTool)?;
    let sms_events: Value =
        serde_json::from_str(SMS_EVENTS_DESCRIPTOR).map_err(|_| UnsupportedTool)?;
    let descriptor = descriptors
        .iter()
        .chain(&extra)
        .chain(std::iter::once(&sms_events))
        .find(|d| d.get("name").and_then(Value::as_str) == Some(name))
        .ok_or(UnsupportedTool)?;
    if descriptor
        .pointer("/annotations/readOnlyHint")
        .and_then(Value::as_bool)
        != Some(true)
        || descriptor
            .pointer("/inputSchema/additionalProperties")
            .and_then(Value::as_bool)
            != Some(false)
    {
        return Err(UnsupportedTool);
    }
    Ok(descriptor.clone())
}

/// Safe corrective example for a rejected integer argument. All emitted
/// names and example values come from the reviewed descriptor; only the
/// JSON value's type is reported, never its contents.
pub fn integer_type_error_hint(request: &Value, error: &ArgumentError) -> Option<String> {
    let ArgumentError::Type(field) = error else {
        return None;
    };
    let name = request.pointer("/params/name")?.as_str()?;
    let descriptor = reviewed_read_tool_descriptor(name).ok()?;
    let spec = descriptor.pointer("/inputSchema/properties")?.get(field.as_str())?;
    if spec.get("type")?.as_str()? != "integer" {
        return None;
    }
    let kind = match request.pointer("/params/arguments")?.get(field.as_str())? {
        Value::Bool(_) => "boolean",
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        Value::Null => return None,
    };
    let example = spec.get("minimum")?.as_i64()?;
    let mut args = Map::new();
    args.insert(field.clone(), json!(example));
    Some(format!(
        "field {field}: expected integer, got {kind}; example: {}",
        Value::Object(args)
    ))
}

/// Exact read-only schema normalization independent of principal kind.
/// Does not perform authorization or a stored-principal restriction check;
/// actual configured-service callers must first verify their own principal
/// and select an allowed service tool. No grant follows from success.
pub fn normalize_read_tool_call_arguments(
    request: &Value,
) -> Result<(Value, Vec<String>), ArgumentError> {
    use ArgumentError::*;
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || request.get("id").map_or(true, Value::is_null)
        || request.get("method").and_then(Value::as_str) != Some("tools/call")
    {
        return Err(Envelope);
    }
    let params = request
        .get("params")
        .and_then(Value::as_object)
        .ok_or(Envelope)?;
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(Envelope)?;
    let descriptor = reviewed_read_tool_descriptor(name)?;
    let schema = &descriptor["inputSchema"];
    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .ok_or(UnsupportedTool)?;
    let empty = Map::new();
    let args = match params.get("arguments") {
        None => &empty,
        Some(v) => v.as_object().ok_or(Arguments)?,
    };
    for key in schema
        .get("required")
        .and_then(Value::as_array)
        .ok_or(UnsupportedTool)?
    {
        let key = key.as_str().ok_or(UnsupportedTool)?;
        if !args.contains_key(key) {
            return Err(Required(key.into()));
        }
    }
    let mut result = Map::new();
    let mut unknown = Vec::new();
    for (field, value) in args {
        let Some(spec) = properties.get(field) else {
            unknown.push(field.clone());
            continue;
        };
        let value = if field == "channel"
            && matches!(name, "userio.channels.list" | "userio.channels.search")
            && value.as_str() == Some("gmail")
        {
            json!("mail")
        } else {
            value.clone()
        };
        let converted = convert(field, spec, &value).ok_or_else(|| Type(field.clone()))?;
        if spec
            .get("enum")
            .and_then(Value::as_array)
            .is_some_and(|values| !values.is_empty() && !values.contains(&converted))
        {
            return Err(Enum(field.clone()));
        }
        result.insert(field.clone(), converted);
    }
    unknown.sort();
    Ok((Value::Object(result), unknown))
}
