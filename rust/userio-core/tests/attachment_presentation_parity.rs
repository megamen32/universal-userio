use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn call(input: Value) -> Value {
    execute_pure(&json!({
        "version":1, "request_id":"attachment-presentation-fixture",
        "operation":"attachment.presentation", "input":input
    }))
}

#[test]
fn independent_metadata_flags_and_overlap() {
    for (mime, suffix, image, video, text, document) in [
        ("text/plain", ".txt", false, false, true, false),
        ("text/plain", ".mp4", false, true, true, false),
        ("image/jpeg", ".txt", true, false, true, false),
        ("image/png", ".mov", true, true, false, false),
        ("text/csv", ".csv", false, false, false, true),
        ("application/octet-stream", ".xlsb", false, false, false, true),
        ("application/json", ".pdf", false, false, true, true),
        ("text/rtf", "", false, false, false, true),
        ("application/vnd.oasis.opendocument.presentation", "", false, false, false, true),
        ("video/x-matroska", ".md", false, true, true, false),
        ("application/octet-stream", ".ass", false, false, true, false),
        ("application/octet-stream", ".bin", false, false, false, false),
        ("", "", false, false, false, false),
        ("TEXT/PLAIN", ".TXT", false, false, false, false),
    ] {
        let result = call(json!({"mime":mime,"suffix":suffix}));
        assert_eq!(result, json!({"version":1,"request_id":"attachment-presentation-fixture","ok":true,
            "result":{"image":image,"video":video,"text":text,"document":document}}));
    }
}

#[test]
fn rejects_malformed_inputs_and_does_not_accept_file_bytes() {
    for input in [
        json!({"mime":null,"suffix":".txt"}),
        json!({"mime":"text/plain","suffix":1}),
        json!({"mime":"text/plain"}),
        json!({"mime":"text/plain","suffix":".txt","dataBase64":"fixture"}),
    ] {
        assert_eq!(call(input),json!({"version":1,"request_id":"attachment-presentation-fixture","ok":false,
            "error":{"code":"invalid_request"}}));
    }
}


#[test]
fn exact_display_metadata_projection() {
    for (input, valid) in [
        (json!({"filename":"файл.txt","content_type":"text/plain","size_decimal":"0"}),true),
        (json!({"filename":"","content_type":"","size_decimal":"1267650600228229401496703205376"}),true),
        (json!({"filename":"file","content_type":"text/plain","size_decimal":"01"}),false),
        (json!({"filename":"file","content_type":"text/plain","size_decimal":"-1"}),false),
        (json!({"filename":"file","content_type":"text/plain","size_decimal":true}),false),
        (json!({"filename":["file"],"content_type":"text/plain","size_decimal":"1"}),false),
        (json!({"filename":"file","content_type":null,"size_decimal":"1"}),false),
        (json!({"filename":"file","content_type":"text/plain","size_decimal":"1","provider_url":"discard"}),false),
    ] {
        let request = json!({"version":1,"request_id":"meta-fixture","operation":"attachment.project_metadata","input":input});
        let expected = if valid {
            json!({"version":1,"request_id":"meta-fixture","ok":true,"result":input})
        } else {
            json!({"version":1,"request_id":"meta-fixture","ok":false,"error":{"code":"invalid_request"}})
        };
        assert_eq!(execute_pure(&request),expected);
    }
}
