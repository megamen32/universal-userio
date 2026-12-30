use super::*;
use serde_json::json;

fn intent() -> Intent {
    Intent::parse(&json!({"text":"Reminder","buttons":[
        {"id":"done","text":"Done"},{"id":"later","text":"Later"}
    ]}))
    .unwrap()
}

#[test]
fn the_inline_query_is_private_and_contains_two_correlated_buttons() {
    let intent = intent();
    let key = "uib_0123456789abcdef0123456789abcdef";
    let query = json!({"id":"query","query":key,"from":{"id":42}});
    assert_eq!(bot::answer(&query, 41, key, &intent), None);
    let response = bot::answer(&query, 42, key, &intent).unwrap();
    assert_eq!(response["is_personal"], true);
    assert_eq!(response["cache_time"], 0);
    let result = &response["results"][0];
    assert_eq!(result["id"], key);
    assert_eq!(result["input_message_content"]["message_text"], "Reminder");
    assert_eq!(
        result["reply_markup"]["inline_keyboard"],
        json!([[
            {"text":"Done","callback_data":format!("{key}:0")},
            {"text":"Later","callback_data":format!("{key}:1")}
        ]])
    );
}

#[test]
fn replay_after_restart_keeps_one_tap_and_exact_request_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.sqlite");
    let scope = r#"["user","account","chat","peer"]"#;
    let j = journal::Journal::open(&path, scope).unwrap();
    let original = j.prepare("reminder-1", &intent(), 123).unwrap();
    assert_eq!(
        j.prepare("reminder-1", &intent(), 123).unwrap().key,
        original.key
    );
    assert!(matches!(
        j.prepare("reminder-1", &intent(), 456),
        Err("invalid_request")
    ));
    assert!(!original.attempted);
    j.begin("reminder-1").unwrap();
    assert!(j.find("reminder-1").unwrap().unwrap().attempted);

    let data = format!("{}:0", original.key);
    let tap = json!({"id":"tg-tap-1","from":{"id":42},"inline_message_id":"opaque","data":data});
    assert_eq!(j.record(&tap, 124).unwrap(), false);
    assert_eq!(j.record(&tap, 123).unwrap(), true);
    // Do not publish a tap as a verified reminder before message readback.
    assert_eq!(j.events(0).unwrap()["events"], json!([]));
    j.confirm("reminder-1", 99).unwrap();
    drop(j);

    let j = journal::Journal::open(&path, scope).unwrap();
    assert_eq!(j.find("reminder-1").unwrap().unwrap().message, Some(99));
    assert_eq!(j.record(&tap, 123).unwrap(), true);
    let events = j.events(0).unwrap();
    assert_eq!(events["events"].as_array().unwrap().len(), 1);
    assert_eq!(events["events"][0]["event_id"], "tg-tap-1");
    assert_eq!(events["events"][0]["request_id"], "reminder-1");
    assert_eq!(events["events"][0]["button_id"], "done");
    assert_eq!(events["events"][0]["message_ref"], "99");
    assert_eq!(
        j.events(events["next_cursor"].as_i64().unwrap()).unwrap()["events"],
        json!([])
    );
    assert_eq!(
        journal::Journal::open(&path, "other-account")
            .unwrap()
            .events(0)
            .unwrap()["events"],
        json!([])
    );
}
