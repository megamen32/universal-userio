use super::super::OpaqueConnectorRef;
use super::*;
fn row() -> MatrixPollRow {
    let owner = "fictional-owner";
    let homeserver = "https://fixture.invalid";
    let matrix_user = "@fixture:fixture.invalid";
    let hash = format!(
        "{:x}",
        Sha256::digest(format!("{owner}\0{homeserver}\0{matrix_user}").as_bytes())
    );
    MatrixPollRow {
        owner: owner.into(),
        account_id: format!("matrix:{}", &hash[..28]),
        own_user: matrix_user.into(),
        reference: OpaqueConnectorRef::parse("connector:aaaaaaaaaaaaaaaaaaaaaaaa".into())
            .ok()
            .unwrap(),
        cursor: None,
    }
}
#[test]
fn fictional_record_validates_exact_identity_and_references_no_provider_call() {
    let row = row();
    let fixture = serde_json::json!({"provider":"matrix","user_id":row.owner,"account_id":row.account_id,
        "matrix_user_id":row.own_user,"homeserver":"https://fixture.invalid","access_token":"fictional-token","device_id":"fictional-device"});
    let bytes = serde_json::to_vec(&fixture).unwrap();
    let got = decode_record(&bytes, &row).ok().unwrap();
    assert!(got.same(&decode_record(&bytes, &row).ok().unwrap()));
    for (field, bad) in [
        ("provider", "email"),
        ("user_id", "other"),
        ("account_id", "matrix:unproved"),
        ("matrix_user_id", "@other:fixture.invalid"),
        ("homeserver", "https://other.invalid"),
        ("access_token", "bad\nheader"),
    ] {
        let mut changed = fixture.clone();
        changed[field] = serde_json::json!(bad);
        assert!(decode_record(&serde_json::to_vec(&changed).unwrap(), &row).is_err());
    }
    assert!(select_process_source(&row, |_| None).is_ok());
    assert!(
        select_process_source(&row, |key| (key == "USERIO_CONNECTION_SECRETS_DIR")
            .then(|| "/unproved".into()))
        .is_err()
    );
    assert!(
        select_process_source(&row, |key| (key == "USERIO_MATRIX_CRYPTO_ACCOUNTS")
            .then(|| format!(" other , {} ", row.account_id).into()))
        .is_err()
    );
}
