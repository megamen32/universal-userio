//! Exercise the actual history decision boundary with a recording reader that
//! would fail if invoked for an impossible historical archive identity.
use super::*;

fn message(sender: Value, source: &str, body: &str, direction: &str) -> Value {
    json!({"message_id":"fictional-row", "source":source, "sender":sender,
        "body":body, "direction":direction})
}

#[test]
fn legacy_nonarchive_messages_do_not_fail_history_or_probe_storage() {
    for msg in [
        message(json!("☎ fixture"), "phone", "Звонок завершён", "system"),
        message(
            json!("not-a-call-uuid"),
            "phone",
            "Звонок завершён после переспроса",
            "system",
        ),
        message(json!("z".repeat(32)), "phone", "Звонок завершён", "system"),
        message(Value::Null, "phone", "Звонок завершён", "system"),
        message(
            json!("01234567-89ab-cdef-0123-456789abcdef"),
            "sms",
            "Звонок завершён",
            "system",
        ),
        message(
            json!("01234567-89ab-cdef-0123-456789abcdef"),
            "phone",
            "Звонок завершён",
            "incoming",
        ),
        message(
            json!("01234567-89ab-cdef-0123-456789abcdef"),
            "phone",
            "Обычное сообщение",
            "system",
        ),
    ] {
        let before = msg.clone();
        let mut reads = 0;
        let reply = read_history_recording_if_possible("phone", &msg, || {
            reads += 1;
            Err::<Value, _>("archive unavailable")
        });
        assert_eq!(reply, Ok(None), "{msg}");
        assert_eq!(reads, 0, "{msg}");
        assert_eq!(msg, before);
    }
}

#[test]
fn valid_and_ambiguous_uuid_still_require_the_existing_verified_archive_reader() {
    for sender in [
        "01234567-89ab-cdef-0123-456789abcdef",
        "0123456789ABCDEF0123456789ABCDEF",
        "urn:uuid:{01234567-89ab-cdef-0123-456789abcdef}",
        "0x123456789abcdef0123456789abcd0",
        "\x0b0000000000000000000000000000000",
        // An unfamiliar Unicode spelling must not turn a potentially valid
        // UUID into an invented absence; keep the strict receipt path.
        "０１２３４５６７８９abcdef0123456789abcdef",
    ] {
        let msg = message(json!(sender), "phone", "Звонок завершён", "system");
        let mut reads = 0;
        let reply = read_history_recording_if_possible("phone", &msg, || {
            reads += 1;
            Err::<Value, _>("strict archive unavailable")
        });
        assert_eq!(reply, Err("strict archive unavailable"), "{sender}");
        assert_eq!(reads, 1, "{sender}");
        let verified = json!({"complete":true,"duration":1,"tracks":[]});
        assert_eq!(
            read_history_recording_if_possible("phone", &msg, || Ok::<_, ()>(verified.clone())),
            Ok(Some(verified))
        );
    }
}
