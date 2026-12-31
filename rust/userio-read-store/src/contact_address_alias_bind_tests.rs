use super::*;
use rusqlite::{params, Connection, OptionalExtension};

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/contact_address_alias_bind.sql"
    ))
    .unwrap();
    db
}

fn alias(db: &Connection, user: &str, address: &str) -> Option<String> {
    db.query_row(
        "SELECT conversation_id FROM contact_address_aliases WHERE user_id=?1 AND address=?2",
        params![user, address],
        |r| r.get(0),
    )
    .optional()
    .unwrap()
}

#[test]
fn gmail_alias_bind_exact_owner_account_plain_casefold_and_repeat() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let raw = " \u{001c}Ｓtraße@EXAMPLE.test\u{001f} ";
    for address in [raw, "ｓtrasse@example.test"] {
        bind_gmail_contact_address(
            &mut db,
            &owner,
            address,
            "contact",
            "gmail",
            "gmail:default",
        )
        .unwrap();
    }
    assert_eq!(
        alias(&db, "owner-a", "ｓtrasse@example.test").as_deref(),
        Some("contact")
    );
    assert_eq!(
        alias(&db, "owner-b", "ｓtrasse@example.test").as_deref(),
        Some("foreign-only")
    );
    assert_eq!(alias(&db, "owner-a", "strasse@example.test"), None); // no NFKC
    bind_gmail_contact_address(
        &mut db,
        &owner,
        "İΣς@EXAMPLE.test",
        "other-contact",
        "gmail:work",
        "gmail:work",
    )
    .unwrap();
    assert_eq!(
        alias(&db, "owner-a", "i\u{0307}σσ@example.test").as_deref(),
        Some("other-contact")
    );
}

#[test]
fn gmail_alias_bind_refuses_foreign_wrong_source_account_and_failed_readback() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let addr = "marker@example.test";
    for (chat, source, account) in [
        ("foreign-only", "gmail", "gmail:default"),
        ("contact", "gmail", "gmail:work"),
        ("other-contact", "gmail", "gmail:work"),
        ("non-mail", "local", "local:default"),
        ("contact", "gmail", ""),
    ] {
        assert!(bind_gmail_contact_address(&mut db, &owner, addr, chat, source, account).is_err());
        assert_eq!(alias(&db, "owner-a", addr), None);
    }
    assert!(bind_gmail_contact_address(
        &mut db,
        &owner,
        " \u{001f} ",
        "contact",
        "gmail",
        "gmail:default"
    )
    .is_err());
    db.execute_batch(
        "CREATE TRIGGER sabotage_bind AFTER INSERT ON contact_address_aliases WHEN NEW.user_id='owner-a'
         BEGIN UPDATE contact_address_aliases SET conversation_id='foreign-only' WHERE user_id=NEW.user_id AND address=NEW.address; END;"
    ).unwrap();
    assert!(
        bind_gmail_contact_address(&mut db, &owner, addr, "contact", "gmail", "gmail:default")
            .is_err()
    );
    assert_eq!(alias(&db, "owner-a", addr), None);
    db.execute_batch("DROP TRIGGER sabotage_bind; PRAGMA query_only=ON;")
        .unwrap();
    assert!(
        bind_gmail_contact_address(&mut db, &owner, addr, "contact", "gmail", "gmail:default")
            .is_err()
    );
    assert_eq!(alias(&db, "owner-a", addr), None);
}
