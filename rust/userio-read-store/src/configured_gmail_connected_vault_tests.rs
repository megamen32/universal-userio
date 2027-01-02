use super::*;
use sha2::{Digest, Sha256};

fn fixture_row() -> GmailRow {
    let account_id = format!(
        "email:{}",
        &format!(
            "{:x}",
            Sha256::digest(b"fixture-owner\0imap.gmail.com\0fixture@gmail.invalid")
        )[..28]
    );
    GmailRow {
        user_id: "fixture-owner".into(),
        account_id,
        display_name: "fixture@gmail.invalid".into(),
        reference: "connector:aaaaaaaabbbbbbbbcccccccc".into(),
    }
}
#[test]
fn exact_fictional_connector_identity_and_explicit_openssl_paths() {
    let row = fixture_row();
    let raw = serde_json::json!({"provider":"email","user_id":row.user_id,"account_id":row.account_id,"host":"imap.gmail.com","port":993,"username":"fixture@gmail.invalid","password":"fixture-password"});
    let record = decode_record(&serde_json::to_vec(&raw).unwrap(), &row).unwrap();
    assert!(record.identity(&row).is_ok());
    for (key, value) in [
        ("provider", "max"),
        ("user_id", "foreign"),
        ("account_id", "email:foreign"),
        ("host", "imap.evil.invalid"),
        ("username", "foreign@gmail.invalid"),
        ("password", "bad\ncredential"),
    ] {
        let mut bad = raw.clone();
        bad[key] = value.into();
        assert!(decode_record(&serde_json::to_vec(&bad).unwrap(), &row).is_err());
    }
    let mut bad = raw.clone();
    bad["port"] = 587.into();
    assert!(decode_record(&serde_json::to_vec(&bad).unwrap(), &row).is_err());
    assert!(select_openssl_policy(|_| None).is_err());
    assert!(select_openssl_policy(
        |k| (k == "SSL_CERT_FILE").then(|| "/etc/ssl/fixture.pem".into())
    )
    .is_err());
    assert!(select_openssl_policy(|k| match k {
        "SSL_CERT_FILE" => Some("/etc/ssl/fixture.pem".into()),
        "SSL_CERT_DIR" => Some("/etc/ssl/fixture-empty".into()),
        _ => None,
    })
    .is_ok());
}

#[path = "configured_gmail_ingress_stage_tests.rs"]
mod ingress_stage_tests;
