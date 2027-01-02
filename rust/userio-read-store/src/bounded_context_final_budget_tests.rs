use super::*;

fn owner() -> AdmittedOwner<'static> {
    AdmittedOwner::from_admission("fictional-owner").unwrap()
}
fn row(id: i64, mid: &str) -> ContextMetadataRow {
    ContextMetadataRow {
        rowid: id,
        source: "local".into(),
        message_id: mid.into(),
        direction: "incoming".into(),
        received_at: id as f64,
    }
}
const M1: &str = r#"{"message_rowid":1,"anchor_id":"rowid:1","source":"local","message_id":"first","sender":"Fictional","direction":"incoming","received_at":1.0,"body":"","body_truncated":false}"#;
const M2: &str = r#"{"message_rowid":2,"anchor_id":"rowid:2","source":"local","message_id":"second","sender":"Fictional","direction":"incoming","received_at":2.0,"body":"","body_truncated":false}"#;
const M3: &str = r#"{"message_rowid":3,"anchor_id":"rowid:3","source":"local","message_id":"attachment","sender":"Fictional","direction":"incoming","received_at":3.0,"body":"","attachments":[{"kind":"doc","size":1}],"body_truncated":false}"#;
fn obs<'a>(
    row: &'a ContextMetadataRow,
    body: Option<&'a str>,
    attachments: Option<bool>,
    wire: Option<&'a str>,
) -> ContextCandidateObservation<'a> {
    ContextCandidateObservation {
        owner: "fictional-owner",
        conversation_id: "fictional-chat",
        rowid: row.rowid,
        source: &row.source,
        message_id: &row.message_id,
        direction: &row.direction,
        received_at: row.received_at,
        sender_lexeme: Some("  Fictional  "),
        body_lexeme: body,
        attachment_list_nonempty: attachments,
        metadata_wire: wire,
    }
}
fn budget<'a>(
    rows: &[ContextMetadataRow],
    observations: &[ContextCandidateObservation<'a>],
    limit: usize,
) -> Result<Vec<BudgetedContextRow<'a>>, ContextBudgetFactsError> {
    project_context_budget(
        &owner(),
        "fictional-chat",
        rows,
        observations,
        rows.len(),
        limit,
    )
}
#[test]
fn legacy_equal_share_prefix_truncation_and_suffix_order() {
    let rows = [row(1, "first"), row(2, "second")];
    let obs = [
        obs(&rows[0], Some("  abcdefghi  "), Some(false), Some(M1)),
        obs(&rows[1], Some("ёжикabc"), Some(false), Some(M2)),
    ];
    let limit = estimated_tokens(M1) + estimated_tokens(M2) + 1 + 7;
    assert_eq!(
        budget(&rows, &obs, limit).unwrap(),
        vec![
            BudgetedContextRow {
                rowid: 1,
                metadata_wire: M1,
                body_prefix: "abcdefghi",
                body_truncated: false,
                allocated_tokens: 3
            },
            BudgetedContextRow {
                rowid: 2,
                metadata_wire: M2,
                body_prefix: "ёжик",
                body_truncated: true,
                allocated_tokens: 4
            }
        ]
    );
    let limit = estimated_tokens(M2) + 1 + 2;
    assert_eq!(
        budget(&rows, &obs, limit).unwrap(),
        vec![BudgetedContextRow {
            rowid: 2,
            metadata_wire: M2,
            body_prefix: "ёж",
            body_truncated: true,
            allocated_tokens: 2
        }]
    );
    assert!(budget(&rows, &obs, estimated_tokens(M2) + 1)
        .unwrap()
        .is_empty());
}
#[test]
fn empty_body_without_attachment_skipped_but_attachment_only_retained() {
    let rows = [row(1, "first"), row(3, "attachment")];
    let skipped = ContextCandidateObservation {
        sender_lexeme: None,
        ..obs(&rows[0], Some("\u{1c} "), Some(false), None)
    };
    let obs = [skipped, obs(&rows[1], Some(""), Some(true), Some(M3))];
    assert_eq!(
        budget(&rows, &obs, estimated_tokens(M3) + 1 + 3).unwrap(),
        vec![BudgetedContextRow {
            rowid: 3,
            metadata_wire: M3,
            body_prefix: "",
            body_truncated: false,
            allocated_tokens: 0
        }]
    );
}
#[test]
fn absent_foreign_mismatched_metadata_or_wire_refuses() {
    let rows = [row(1, "first")];
    let good = obs(&rows[0], Some("abc"), Some(false), Some(M1));
    for wrong in [
        ContextCandidateObservation {
            owner: "foreign",
            ..good
        },
        ContextCandidateObservation {
            conversation_id: "other-chat",
            ..good
        },
        ContextCandidateObservation {
            source: "other",
            ..good
        },
        ContextCandidateObservation { rowid: 2, ..good },
        ContextCandidateObservation {
            body_lexeme: None,
            ..good
        },
        ContextCandidateObservation {
            metadata_wire: None,
            ..good
        },
        ContextCandidateObservation {
            attachment_list_nonempty: None,
            ..good
        },
        ContextCandidateObservation {
            attachment_list_nonempty: Some(true),
            ..good
        },
        ContextCandidateObservation {
            metadata_wire: Some(M2),
            ..good
        },
        ContextCandidateObservation {
            metadata_wire: Some(" {} "),
            ..good
        },
    ] {
        assert!(budget(&rows, &[wrong], 1000).is_err());
    }
    let body_wire = M1.replace("\"body\":\"\"", "\"body\":\"fictional-marker\"");
    assert!(budget(
        &rows,
        &[ContextCandidateObservation {
            metadata_wire: Some(&body_wire),
            ..good
        }],
        1000
    )
    .is_err());
    assert!(budget(&rows, &[], 1000).is_err());
}
