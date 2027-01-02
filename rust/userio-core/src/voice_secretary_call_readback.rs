//! Existing protected Secretary call receipt, after scoped retained read.
//! No DB, token, queue, dial or provider access.
use serde_json::{json, Value};

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
fn project(facts: &Value) -> Result<Value, &'static str> {
    let (Some(request), Some(owner), Some(recipient)) = (
        facts["request_id"].as_str(),
        facts["owner"].as_str(),
        facts["recipient"].as_str(),
    ) else {
        return Err("RECORD_BINDING_INVALID");
    };
    let mut result = json!({"requestId":request,"callId":null,"recipientE164":recipient,
        "state":"NOT_FOUND","receipt":null,"ownerUserId":owner,"sourceRef":null});
    let row = &facts["row"];
    if row.is_null() {
        return Ok(result);
    }
    let payload: Value = row["payload_json"]
        .as_str()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .ok_or("RECORD_BINDING_INVALID")?;
    let saved = &payload["secretary_call"];
    if saved["requestId"].as_str() != Some(request)
        || saved["ownerUserId"].as_str() != Some(owner)
        || saved["recipientE164"].as_str() != Some(recipient)
        || !saved["sourceRef"].is_string()
    {
        return Err("RECORD_BINDING_INVALID");
    }
    let deliveries = facts["deliveries"]
        .as_array()
        .ok_or("DELIVERY_BINDING_INVALID")?;
    if deliveries.len() > 1
        || deliveries
            .iter()
            .any(|d| d["channel"].as_str() != Some("phone.call"))
    {
        return Err("DELIVERY_BINDING_INVALID");
    }
    let delivery = deliveries.first();
    let status = delivery
        .and_then(|d| d["status"].as_str())
        .unwrap_or("suppressed");
    let mut state = match status {
        "queued" => "QUEUED",
        "claimed" => "DISPATCHING",
        "sending" | "uncertain" => "UNKNOWN",
        "sent" => "INITIATED",
        "failed" => "FAILED",
        "cancelled" | "superseded" => "CANCELLED",
        "suppressed" if delivery.is_none() => "SUPPRESSED",
        _ => "UNKNOWN",
    };
    let provider: Value = delivery
        .and_then(|d| d["result_json"].as_str())
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or(Value::Null);
    let primary = &provider["call_id"];
    let alias = &provider["callId"];
    let candidate = if truthy(primary) && truthy(alias) && primary != alias {
        &Value::Null
    } else if truthy(primary) {
        primary
    } else {
        alias
    };
    let call_id = candidate
        .as_str()
        .filter(|id| !id.is_empty() && id.chars().count() <= 256);
    if state == "INITIATED" && call_id.is_none() {
        state = "UNKNOWN";
    }
    result["callId"] = json!(call_id);
    result["state"] = json!(state);
    result["sourceRef"] = saved["sourceRef"].clone();
    result["receipt"] = json!({"eventId":row["event_id"],"incidentId":row["incident_id"],
        "deliveryId":delivery.map(|d|&d["id"]),"deliveryState":status,"callId":call_id});
    Ok(result)
}
pub fn voice_secretary_call_readback(raw: &str) -> String {
    let result = serde_json::from_str::<Value>(raw)
        .map_err(|_| "RECORD_BINDING_INVALID")
        .and_then(|facts| project(&facts));
    match result {
        Ok(result) => json!({"ok":true,"result":result}),
        Err(error) => json!({"ok":false,"error":error}),
    }
    .to_string()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_call_receipt_and_conflicting_alias() {
        let saved = json!({"secretary_call":{"requestId":"r","ownerUserId":"o","recipientE164":"fixture","sourceRef":"source"}});
        let mut facts = json!({"request_id":"r","owner":"o","recipient":"fixture",
            "row":{"event_id":"e","incident_id":"i","payload_json":saved.to_string()},
            "deliveries":[{"id":"d","channel":"phone.call","status":"sent","result_json":"{\"call_id\":\"c\"}"}]});
        assert_eq!(project(&facts).unwrap()["state"], "INITIATED");
        facts["deliveries"][0]["result_json"] = json!("{\"call_id\":\"a\",\"callId\":\"b\"}");
        let result = project(&facts).unwrap();
        assert_eq!(result["state"], "UNKNOWN");
        assert!(result["callId"].is_null());
        facts["owner"] = json!("foreign");
        assert_eq!(project(&facts).unwrap_err(), "RECORD_BINDING_INVALID");
    }
}
