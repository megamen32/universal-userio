use serde_json::{json, Value};
use userio_core::command::execute_pure;
use userio_core::source_projection::{canonical_author, canonical_source, Author, Routing, Source};

fn s<'a>(v: &'a Value, key: &str) -> &'a str { v[key].as_str().unwrap() }
fn b(v: &Value, key: &str) -> bool { v[key].as_bool().unwrap() }

#[test]
fn canonical_projections_match_python_reference() {
    let fixtures: Value = serde_json::from_str(include_str!("fixtures/source_projection_v1.json")).unwrap();
    for row in fixtures.as_array().unwrap() {
        let r = &row["lexemes"];
        let r = Routing {
            author_id:s(r,"author_id"), author_name:s(r,"author_name"),
            author_username:s(r,"author_username"), author_first_name:s(r,"author_first_name"),
            author_last_name:s(r,"author_last_name"), reply_to_message_id:s(r,"reply_to_message_id"),
            reply_to_msg_id:s(r,"reply_to_msg_id"), reply_to_top_id:s(r,"reply_to_top_id"),
            thread_id:s(r,"thread_id"), forum_topic:b(r,"forum_topic"),
            is_exact_account_mention:b(r,"is_exact_account_mention"), is_reply_to_account:b(r,"is_reply_to_account"),
        };
        let a = &row["author"];
        let author = canonical_author(Author {
            channel:s(a,"channel"), account_ref:s(a,"account_ref"),
            conversation_kind:s(a,"conversation_kind"), peer_id:s(a,"peer_id"),
            direction:s(a,"direction"), sender:s(a,"sender"),
            sender_name:s(a,"sender_name"), gmail_sender_id:s(a,"gmail_sender_id"),
        }, r);
        let x = &row["source"];
        let source = canonical_source(Source {
            account_ref:s(x,"account_ref"),conversation_id:s(x,"conversation_id"),
            peer_id:s(x,"peer_id"),conversation_kind:s(x,"conversation_kind"),
            channel:s(x,"channel"),message_id:s(x,"message_id"),
            provider_message_id:s(x,"provider_message_id"),direction:s(x,"direction"),
            thread_id:s(x,"thread_id"),reply_to:s(x,"reply_to"),
        },r);
        assert_eq!(author,row["expected_author"],"case {}",row["id"]);
        assert_eq!(source,row["expected_source"],"case {}",row["id"]);
    }
}


#[test]
fn command_projection_parity_and_malformed_lexemes() {
    let fixtures: Value = serde_json::from_str(include_str!("fixtures/source_projection_v1.json")).unwrap();
    let rows = fixtures.as_array().unwrap();
    assert_eq!(rows.len(), 27);
    for row in rows {
        for kind in ["author","source"] {
            let input = match kind {
                "author" => json!({"author":row["author"],"routing":row["lexemes"]}),
                _ => json!({"source":row["source"],"routing":row["lexemes"]}),
            };
            let id = format!("{}-{kind}",row["id"]);
            let mut request = json!({"version":1,"request_id":id,
                "operation":format!("message.project_{kind}"),"input":input});
            let expected = &row[format!("expected_{kind}").as_str()];
            assert_eq!(execute_pure(&request),json!({"version":1,"request_id":id,"ok":true,"result":expected}));
            request["input"]["routing"]["forum_topic"] = json!(1);
            assert_eq!(execute_pure(&request),json!({"version":1,"request_id":id,"ok":false,
                "error":{"code":"invalid_request"}}));
        }
    }
}
