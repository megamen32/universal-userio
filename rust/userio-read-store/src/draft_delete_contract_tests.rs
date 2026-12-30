use super::*;

fn fixture(status: Option<&str>) -> DisposableDeleteFixture {
    let f = DisposableDeleteFixture::new().unwrap();
    f.connection
        .execute_batch(include_str!("../tests/fixtures/draft_edit_effect.sql"))
        .unwrap();
    if let Some(status) = status {
        f.connection.execute(
            "INSERT INTO drafts VALUES ('owner-a','fixture-draft','fixture-chat','body',?1,40000,'receipt')",
            [status],
        ).unwrap();
        f.connection.execute("INSERT INTO draft_context_snapshots VALUES ('owner-a','fixture-draft','fixture-context')",[]).unwrap();
    }
    f
}
fn count(f: &DisposableDeleteFixture, owner: &str) -> i64 {
    f.connection
        .query_row(
            "SELECT COUNT(*) FROM drafts WHERE user_id=?1 AND id='fixture-draft'",
            [owner],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn legacy_owned_named_delete_reply_and_exact_status_guard() {
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let raw = "/v1/drafts/fixture-draft/?ignored=1";
    let request = VerifiedDraftDelete {
        owner: &owner,
        selected_id: "fixture-draft",
        method: "DELETE",
        raw_target: raw,
    };
    for status in [
        None,
        Some("proposed"),
        Some("rejected"),
        Some("legacy-other"),
        Some("approved"),
        Some("sending"),
        Some("delivery_unknown"),
    ] {
        let mut f = fixture(status);
        let before: i64 = f
            .connection
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap();
        let reply = compose_delete(&mut f, "DELETE", raw, Some(&request));
        let blocked = matches!(status, Some("approved" | "sending" | "delivery_unknown"));
        let expected = if blocked {
            error(409, "approved drafts are immutable receipts")
        } else {
            deleted(status.is_some())
        };
        assert_eq!(reply, expected);
        assert_eq!(count(&f, "owner-a"), if blocked { 1 } else { 0 });
        assert_eq!(count(&f, "owner-b"), 1);
        assert_eq!(
            f.connection
                .query_row(
                    "SELECT COUNT(*) FROM drafts WHERE user_id='owner-a' AND id='old-other'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        let after: i64 = f
            .connection
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            after - before,
            if blocked || status.is_none() { 0 } else { 1 }
        );
        assert!(f.connection.is_autocommit());
        if !blocked {
            assert_eq!(
                compose_delete(&mut f, "DELETE", raw, Some(&request)),
                deleted(false)
            );
        }
    }
}
#[test]
fn strict_raw_selection_and_missing_or_wrong_fact_refuse_before_effect() {
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let raw = "/v1/drafts/fixture-draft";
    let request = VerifiedDraftDelete {
        owner: &owner,
        selected_id: "fixture-draft",
        method: "DELETE",
        raw_target: raw,
    };
    let mut f = fixture(Some("proposed"));
    assert_eq!(
        compose_delete(&mut f, "DELETE", raw, None),
        error(503, "draft deletion unavailable")
    );
    assert_eq!(
        compose_delete(&mut f, "PATCH", raw, Some(&request)),
        error(405, "method not allowed")
    );
    assert_eq!(
        compose_delete(&mut f, "DELETE", "/v1/drafts/foreign", Some(&request)),
        error(403, "forbidden")
    );
    let encoded = "/v1/drafts/%66ixture-draft";
    let wrong = VerifiedDraftDelete {
        owner: &owner,
        selected_id: "fixture-draft",
        method: "DELETE",
        raw_target: encoded,
    };
    assert_eq!(
        compose_delete(&mut f, "DELETE", encoded, Some(&wrong)),
        error(403, "forbidden")
    );
    let raw_id = VerifiedDraftDelete {
        owner: &owner,
        selected_id: "%66ixture-draft",
        method: "DELETE",
        raw_target: encoded,
    };
    assert_eq!(
        compose_delete(&mut f, "DELETE", encoded, Some(&raw_id)),
        deleted(false)
    );
    let empty = VerifiedDraftDelete {
        owner: &owner,
        selected_id: "",
        method: "DELETE",
        raw_target: "/v1/drafts/",
    };
    assert_eq!(
        compose_delete(&mut f, "DELETE", "/v1/drafts/", Some(&empty)),
        deleted(false)
    );
    assert_eq!(count(&f, "owner-a"), 1);
    f.connection
        .execute_batch("CREATE TEMP TABLE drafts(status TEXT);")
        .unwrap();
    assert_eq!(
        compose_delete(&mut f, "DELETE", raw, Some(&request)),
        error(503, "draft deletion unavailable")
    );
    assert_eq!(
        f.connection
            .query_row(
                "SELECT COUNT(*) FROM main.drafts WHERE user_id='owner-a' AND id='fixture-draft'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}
#[test]
fn cas_and_failed_commit_do_not_claim_success_or_remove_row() {
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let raw = "/v1/drafts/fixture-draft";
    let request = VerifiedDraftDelete {
        owner: &owner,
        selected_id: "fixture-draft",
        method: "DELETE",
        raw_target: raw,
    };
    for (trigger,expected) in [
        ("CREATE TRIGGER fixture_race BEFORE DELETE ON drafts WHEN old.user_id='owner-a' AND old.id='fixture-draft' BEGIN SELECT RAISE(IGNORE); END",error(409,"draft changed during deletion")),
        ("CREATE TRIGGER fixture_defer AFTER DELETE ON drafts WHEN old.user_id='owner-a' AND old.id='fixture-draft' BEGIN INSERT INTO fixture_child VALUES (999); END",error(503,"draft deletion unavailable")),
    ]{
        let mut f=fixture(Some("proposed"));
        f.connection.execute_batch(trigger).unwrap();
        assert_eq!(compose_delete(&mut f,"DELETE",raw,Some(&request)),expected);
        assert_eq!(count(&f,"owner-a"),1);
        assert_eq!(count(&f,"owner-b"),1);
        assert!(f.connection.is_autocommit());
    }
}
