use super::*;
use serde_json::{json, Value};

fn inputs() -> (
    Vec<Contact<'static>>,
    Vec<Name<'static>>,
    Vec<Profile<'static>>,
    Vec<Message<'static>>,
    Vec<ExistingDocument<'static>>,
) {
    (
        vec![
            Contact {
                owner: "a",
                id: "c2",
                source: "max",
                sender: "@Alias",
                identity: Some("Ё"),
                account: "acct",
                peer: "peer",
            },
            Contact {
                owner: "a",
                id: "c1",
                source: "sms",
                sender: "Other",
                identity: None,
                account: "",
                peer: "",
            },
            Contact {
                owner: "a",
                id: "c0",
                source: "sms",
                sender: "Already",
                identity: None,
                account: "",
                peer: "",
            },
        ],
        vec![
            Name {
                owner: "a",
                source: "max",
                sender: "@Alias",
                name: "Wrong key",
            },
            Name {
                owner: "a",
                source: "max",
                sender: "chat:acct:peer",
                name: "Nick",
            },
            Name {
                owner: "a",
                source: "sms",
                sender: "Other",
                name: "Local name",
            },
        ],
        vec![Profile {
            owner: "a",
            conversation: "c2",
            fields: ["Ｓ", "First", "Last", ""],
        }],
        vec![
            Message {
                owner: "a",
                conversation: "c2",
                rowid: 8,
                sender: "Second",
                body: "Body",
                deleted: false,
            },
            Message {
                owner: "a",
                conversation: "c1",
                rowid: 3,
                sender: "First",
                body: "Straße",
                deleted: false,
            },
            Message {
                owner: "a",
                conversation: "c0",
                rowid: 7,
                sender: "No",
                body: "Deleted",
                deleted: true,
            },
            Message {
                owner: "a",
                conversation: "c2",
                rowid: 9,
                sender: "Indexed",
                body: "Already",
                deleted: false,
            },
        ],
        vec![
            ExistingDocument {
                owner: "a",
                conversation: "c0",
                kind: "contact",
                message_rowid: None,
            },
            ExistingDocument {
                owner: "a",
                conversation: "c2",
                kind: "message",
                message_rowid: Some(9),
            },
        ],
    )
}

fn json_plan(plan: Plan) -> Value {
    match plan {
        Plan::ExistingMarkerObserved => json!("marker"),
        Plan::Candidates(items) => json!(items
            .into_iter()
            .map(|item| match item {
                Candidate::Contact { conversation, text } =>
                    json!([conversation, "contact", null, text]),
                Candidate::Message {
                    conversation,
                    rowid,
                    text,
                } => json!([conversation, "message", rowid, text]),
            })
            .collect::<Vec<_>>()),
    }
}

#[test]
fn legacy_reference_order_budget_and_projection() {
    let (contacts, names, profiles, messages, documents) = inputs();
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/search_backfill_private_plan.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let got = plan(
            "a",
            case["marker"].as_str(),
            case["limit"].as_i64().unwrap(),
            &contacts,
            &names,
            &profiles,
            &messages,
            &documents,
        )
        .unwrap();
        assert_eq!(json_plan(got), case["expected"], "{case}");
    }
}

#[test]
fn incoherent_or_foreign_facts_never_form_candidates() {
    let (mut contacts, names, profiles, mut messages, mut documents) = inputs();
    contacts[0].owner = "foreign";
    assert_eq!(
        plan("a", None, 2, &contacts, &names, &profiles, &messages, &documents),
        Err(IncoherentFacts)
    );
    contacts[0].owner = "a";
    messages[0].conversation = "unknown";
    assert_eq!(
        plan("a", None, 2, &contacts, &names, &profiles, &messages, &documents),
        Err(IncoherentFacts)
    );
    messages[0].conversation = "c2";
    documents[0].owner = "foreign";
    assert_eq!(
        plan("a", None, 2, &contacts, &names, &profiles, &messages, &documents),
        Err(IncoherentFacts)
    );
    documents[0].owner = "a";
    messages[0].rowid = messages[1].rowid;
    assert_eq!(
        plan("a", None, 2, &contacts, &names, &profiles, &messages, &documents),
        Err(IncoherentFacts)
    );
}
