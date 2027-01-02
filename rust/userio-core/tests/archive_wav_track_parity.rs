use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn input(size: u64, channels: u64, width: u64, rate: u64, frames: u64, expected: Value) -> Value {
    json!({"initial_file_bytes":size,"channels":channels,"sample_width":width,
           "sample_rate":rate,"frames":frames,"manifest_rate":expected})
}

fn execute(input: Value) -> Value {
    execute_pure(
        &json!({"version":1,"request_id":"wav-fixture","operation":"archive.wav_track","input":input}),
    )
}

#[test]
fn wav_metadata_policy_matches_archive_accounting_and_full_reader() {
    let cases = [
        (input(124, 1, 2, 8000, 40, json!(8000)), Some(40)),
        (input(44, 1, 2, 8000, 0, json!(8000)), Some(0)),
        (input(204, 2, 2, 8000, 40, Value::Null), None),
        (input(84, 1, 1, 8000, 40, json!(8000)), None),
        (input(124, 1, 2, 12000, 40, json!(8000)), None),
        (input(124, 1, 2, 12000, 40, Value::Null), Some(40)),
        (input(124, 1, 2, 22050, 40, Value::Null), None),
        // The historical accounting cap is global: low-rate PCM above two
        // hours can pass accounting while the full archive reader refuses.
        (
            input(115_200_046, 1, 2, 8000, 57_600_001, Value::Null),
            Some(57_600_001),
        ),
        (
            input(115_200_046, 1, 2, 8000, 57_600_001, json!(8000)),
            None,
        ),
        (
            input(691_200_046, 1, 2, 48000, 345_600_001, Value::Null),
            None,
        ),
        (input(43, 1, 2, 8000, 0, Value::Null), None),
        (input(44, 1, 2, 8000, u64::MAX, Value::Null), None),
        // A pre-open stat is not proof of final file size. Its bound passes;
        // Python must compare the exact observed size to 44 + pcm_bytes.
        (input(125, 1, 2, 8000, 40, json!(8000)), Some(40)),
    ];
    for (payload, expected) in cases {
        let result = match expected {
            Some(frames) => json!({"valid":true,"frames":frames,"pcm_bytes":frames*2}),
            None => json!({"valid":false,"frames":0,"pcm_bytes":0}),
        };
        assert_eq!(
            execute(payload),
            json!({"version":1,"request_id":"wav-fixture","ok":true,"result":result})
        );
    }
}

#[test]
fn wav_command_rejects_non_numeric_or_extra_fields() {
    let expected = json!({"version":1,"request_id":"wav-fixture","ok":false,"error":{"code":"invalid_request"}});
    let mut boolean = input(124, 1, 2, 8000, 40, json!(true));
    assert_eq!(execute(boolean.clone()), expected);
    boolean["manifest_rate"] = json!(8000);
    boolean["frames"] = json!(-1);
    assert_eq!(execute(boolean), expected);
    let mut extra = input(124, 1, 2, 8000, 40, Value::Null);
    extra["path"] = json!("fixture-only");
    assert_eq!(execute(extra), expected);
}

#[test]
fn canonical_binary_header_decoder_refuses_unsupported_and_inconsistent_frames() {
    fn header() -> Vec<u8> {
        let mut h = vec![];
        h.extend(b"RIFF");
        h.extend(116u32.to_le_bytes());
        h.extend(b"WAVEfmt ");
        h.extend(16u32.to_le_bytes());
        h.extend(1u16.to_le_bytes());
        h.extend(1u16.to_le_bytes());
        h.extend(8000u32.to_le_bytes());
        h.extend(16000u32.to_le_bytes());
        h.extend(2u16.to_le_bytes());
        h.extend(16u16.to_le_bytes());
        h.extend(b"data");
        h.extend(80u32.to_le_bytes());
        h
    }
    let decode = |h: Vec<u8>, size: u64, rate: serde_json::Value| {
        let response = userio_core::command::execute_pure(&serde_json::json!({
            "version":1,"request_id":"wave-header","operation":"archive.decode_wav_header",
            "input":{"header":h,"initial_file_bytes":size,"manifest_rate":rate}
        }));
        assert_eq!(response["ok"], true);
        response["result"].clone()
    };
    assert_eq!(
        decode(header(), 124, serde_json::json!(8000)),
        serde_json::json!({"valid":true,"frames":40,"pcm_bytes":80})
    );
    for offset in [0, 4, 8, 12, 16, 20, 22, 24, 28, 32, 34, 36, 40] {
        let mut bad = header();
        bad[offset] ^= 1;
        assert_eq!(
            decode(bad, 124, serde_json::json!(8000))["valid"],
            false,
            "{offset}"
        );
    }
    assert_eq!(
        decode(header(), 125, serde_json::Value::Null)["valid"],
        false
    );
    assert_eq!(
        decode(header(), 124, serde_json::json!(12000))["valid"],
        false
    );
    let mut short = header();
    short.pop();
    assert_eq!(decode(short, 124, serde_json::Value::Null)["valid"], false);
}
