//! Pure owner-configurable limit selection. Python adapters provide canonical
//! integer lexemes because their legacy conversion accepts arbitrary integers,
//! Unicode decimal digits, bools and truncated floats. No environment/storage I/O.
use crate::command::keys;
use serde_json::{json, Map, Value};

const MIB: u64 = 1024 * 1024;
const DEFAULTS: [(&str,u64);8] = [
    ("mcp_file_bytes",256*MIB), ("stt_response_bytes",64*MIB),
    ("ocr_max_input_bytes",64*MIB), ("ocr_max_dimension",16384),
    ("ocr_max_alloc_bytes",1024*MIB), ("ocr_output_chars",64000),
    ("stt_deadline_seconds",120), ("embedding_deadline_seconds",180),
];

enum Candidate<'a> {
    Invalid,
    Overflow,
    Integer { wire: &'a str, positive: bool },
}

fn decode(value: &Value) -> Option<Candidate<'_>> {
    if value.is_null() {
        return Some(Candidate::Invalid);
    }
    let wire = value.as_str()?;
    if wire == "overflow" {
        return Some(Candidate::Overflow);
    }
    let (negative,digits) = if let Some(digits)=wire.strip_prefix("-0x") {
        (true,digits)
    } else {
        (false,wire.strip_prefix("0x")?)
    };
    // Canonical Python hex(int) lexical contract, no fixed magnitude limit.
    if digits.is_empty() || (digits.starts_with('0') && (digits.len()!=1 || negative))
        || !digits.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
    {
        return None;
    }
    Some(Candidate::Integer { wire, positive: !negative && digits!="0" })
}

fn valid_map(map: &Map<String,Value>) -> bool {
    map.iter().all(|(name,value)| DEFAULTS.iter().any(|(key,_)| *key==name.as_str())
        && decode(value).is_some())
}

pub(crate) fn evaluate(input: &Value) -> Option<Value> {
    if !keys(input,&["saved","environment"]) {
        return None;
    }
    let (saved,environment)=(input["saved"].as_object()?, input["environment"].as_object()?);
    if !valid_map(saved) || !valid_map(environment) {
        return None;
    }
    let mut limits=Map::new();
    for (name,default) in DEFAULTS {
        // Presence wins even if the saved value is invalid or nonpositive:
        // the old policy falls directly to the documented default, not env.
        let selected=saved.get(name).map(|v|("saved",v))
            .or_else(||environment.get(name).map(|v|("environment",v)));
        let wire=match selected {
            Some((source,value))=>match decode(value)? {
                Candidate::Integer {wire,positive:true}=>wire.to_owned(),
                Candidate::Overflow=>return Some(json!({"overflow":{"source":source,"field":name}})),
                _=>format!("{default:#x}"),
            },
            None=>format!("{default:#x}"),
        };
        limits.insert(name.to_owned(),Value::String(wire));
    }
    Some(json!({"limits":limits}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_precedence_and_default_bounds() {
        let field="embedding_deadline_seconds";
        let empty=json!({"saved":{},"environment":{}});
        let defaults=evaluate(&empty).unwrap();
        for (name,default) in DEFAULTS {
            assert_eq!(defaults["limits"][name],format!("{default:#x}"));
        }
        for (saved,expected) in [
            (Value::Null,"0xb4"), (json!("0x0"),"0xb4"), (json!("-0x1"),"0xb4"),
            (json!("0x1"),"0x1"), (json!("0x11"),"0x11"),
        ] {
            let input=json!({"saved":{"embedding_deadline_seconds":saved},
                "environment":{"embedding_deadline_seconds":"0x23"}});
            assert_eq!(evaluate(&input).unwrap()["limits"][field],expected);
        }
        let input=json!({"saved":{},"environment":{"embedding_deadline_seconds":"0x23"}});
        assert_eq!(evaluate(&input).unwrap()["limits"][field],"0x23");
    }

    #[test]
    fn no_magnitude_truncation_and_only_selected_overflow() {
        let huge=format!("0x1{}","0".repeat(5000));
        let input=json!({"saved":{"mcp_file_bytes":huge.clone()},
            "environment":{"mcp_file_bytes":"overflow"}});
        assert_eq!(evaluate(&input).unwrap()["limits"]["mcp_file_bytes"],huge);
        let input=json!({"saved":{"mcp_file_bytes":"overflow"},"environment":{"mcp_file_bytes":"0x1"}});
        assert_eq!(evaluate(&input),Some(json!({"overflow":{"source":"saved","field":"mcp_file_bytes"}})));
        let input=json!({"saved":{},"environment":{"mcp_file_bytes":"overflow"}});
        assert_eq!(evaluate(&input),Some(json!({"overflow":{"source":"environment","field":"mcp_file_bytes"}})));
    }

    #[test]
    fn malformed_lexemes_and_non_limit_keys_rejected() {
        for raw in [json!("0x"),json!("0x00"),json!("-0x0"),json!("0xA"),json!(1),json!(true)] {
            assert!(evaluate(&json!({"saved":{"mcp_file_bytes":raw},"environment":{}})).is_none());
        }
        assert!(evaluate(&json!({"saved":{"unrelated":"0x1"},"environment":{}})).is_none());
    }
}
