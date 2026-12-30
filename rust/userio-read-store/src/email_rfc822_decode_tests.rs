use super::*;
use crate::email_imap_read::{
    BoundEmailImapConnection, BoundEmailImapFactory, ImapStatus, NativeEmailImapRead, Rfc822Reply,
    UidSearchReply,
};
use serde_json::{json, Value};
use userio_core::native_email_read::{EmailPageRequest, EmailReadEffects};

fn fixtures() -> Vec<Value> {
    serde_json::from_str(include_str!("../tests/fixtures/email_rfc822_v1.json")).unwrap()
}

fn row_json(row: EmailHistoryRow<String>) -> Value {
    json!({
        "uid": row.uid,
        "sender": row.sender,
        "body": row.body,
        "message_id": row.message_id,
        "reply_to_message_id": row.reply_to_message_id,
        "date": row.date,
        "attachments": row.attachments.into_iter().map(|entry| {
            json!({"filename": entry.filename, "media_type": entry.media_type})
        }).collect::<Vec<_>>(),
    })
}

#[test]
fn exact_existing_rfc822_read_row_fixtures() {
    let mut decoder = NativeRfc822Decoder;
    for fixture in fixtures() {
        let uid = fixture["expected"]["uid"].as_u64().unwrap() as u32;
        let raw = fixture["raw"].as_str().unwrap();
        let row = decoder.decode(uid, raw.as_bytes()).unwrap();
        assert_eq!(row_json(row), fixture["expected"], "{}", fixture["name"]);
    }
}

struct FixtureImap;
impl BoundEmailImapFactory for FixtureImap {
    type Error = ();
    type Connection = Self;
    fn open(&mut self) -> Result<Self::Connection, Self::Error> {
        Ok(Self)
    }
}
impl BoundEmailImapConnection for FixtureImap {
    type Error = ();
    fn select_inbox(&mut self) -> Result<ImapStatus, Self::Error> {
        Ok(ImapStatus::Ok)
    }
    fn search_all_uids(&mut self) -> Result<UidSearchReply, Self::Error> {
        Ok(UidSearchReply {
            status: ImapStatus::Ok,
            first: Some(b"1 4".to_vec()),
        })
    }
    fn fetch_rfc822(&mut self, uid: u32) -> Result<Rfc822Reply, Self::Error> {
        let fixture = fixtures()
            .into_iter()
            .find(|f| f["expected"]["uid"].as_u64() == Some(u64::from(uid)))
            .unwrap();
        Ok(Rfc822Reply {
            status: ImapStatus::Ok,
            first_is_none: false,
            first_literal: Some(fixture["raw"].as_str().unwrap().as_bytes().to_vec()),
        })
    }
    fn logout(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

#[test]
fn fixed_read_page_continues_after_legacy_recoverable_malformed_transfer() {
    let mut port = NativeEmailImapRead::from_existing_transport(FixtureImap, NativeRfc822Decoder);
    let rows = port.fetch_page(EmailPageRequest { limit: 2 }).unwrap();
    assert_eq!(
        rows.iter().map(|row| row.uid).collect::<Vec<_>>(),
        vec![4, 1]
    );
    assert_eq!(rows[0].body, "valid after malformed part");
    assert_eq!(rows[1].body, "Hello fixture");
}
