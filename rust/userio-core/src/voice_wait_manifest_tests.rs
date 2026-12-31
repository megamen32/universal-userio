use super::*;
#[test]
fn exact_order_text_file_and_unknown_fields() {
    let rows = (0..30).map(|i| serde_json::json!({"text":format!("Ждём {i}"),"file":format!("nested/{i}.wav"),"ignored":i})).collect::<Vec<_>>();
    let parsed = parse_wait_manifest(&serde_json::to_string(&rows).unwrap()).unwrap();
    assert_eq!(parsed.len(),30);
    assert_eq!(parsed[0],("Ждём 0".into(),"nested/0.wav".into()));
    assert_eq!(parsed[29],("Ждём 29".into(),"nested/29.wav".into()));
}
#[test]
fn malformed_count_and_types_refuse() {
    assert!(parse_wait_manifest("[]").is_err());
    assert!(parse_wait_manifest("{}").is_err());
    assert!(parse_wait_manifest("[").is_err());
    let mut rows = vec![serde_json::json!({"text":"x","file":"a.wav"});30];
    rows[29] = serde_json::json!({"text":"x","file":null});
    assert!(parse_wait_manifest(&serde_json::to_string(&rows).unwrap()).is_err());
}
