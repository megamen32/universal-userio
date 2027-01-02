//! Native equivalent of SmtpImapTransport.fetch/fetch_raw for the direct
//! Email SDK. The caller supplies its already selected IMAP connection
//! factory and RFC822 decoder; no credentials, account lookup or provider
//! connection creation code lives in this orchestration.
use userio_core::native_email_read::{
    EmailHistoryRow, EmailOneRequest, EmailPageRequest, EmailReadEffects,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImapStatus { Ok, No, Bad }

/// First search datum, preserving a null datum as an empty UID list. A client
/// adapter must reject a missing/malformed response before returning this.
pub struct UidSearchReply {
    pub status: ImapStatus,
    pub first: Option<Vec<u8>>,
}

/// First tuple literal from the legacy RFC822 fetch response. The page path
/// additionally skips a leading null part; the exact fetch path does not.
pub struct Rfc822Reply {
    pub status: ImapStatus,
    pub first_is_none: bool,
    pub first_literal: Option<Vec<u8>>,
}

/// Existing fixed read commands only. Each session is already bound to the
/// selected account. SELECT uses its default INBOX, not a received selector.
pub trait BoundEmailImapConnection {
    type Error;
    fn select_inbox(&mut self) -> Result<ImapStatus, Self::Error>;
    fn search_all_uids(&mut self) -> Result<UidSearchReply, Self::Error>;
    fn fetch_rfc822(&mut self, uid: u32) -> Result<Rfc822Reply, Self::Error>;
    fn logout(&mut self) -> Result<(), Self::Error>;
}

pub trait BoundEmailImapFactory {
    type Error;
    type Connection: BoundEmailImapConnection<Error = Self::Error>;
    fn open(&mut self) -> Result<Self::Connection, Self::Error>;
}

/// RFC822 parsing is separate from IMAP ordering and must not invent MIME,
/// address, attachment or date facts. No network effect belongs here.
pub trait EmailRfc822Decoder {
    type Error;
    fn decode(&mut self, uid: u32, raw: &[u8]) -> Result<EmailHistoryRow<String>, Self::Error>;
}

#[derive(Debug, Eq, PartialEq)]
pub enum EmailImapError<E, D> {
    Transport(E),
    Decode(D),
    SearchFailed(ImapStatus),
    InvalidUid,
}

pub struct NativeEmailImapRead<F, D> {
    factory: F,
    decoder: D,
}

impl<F, D> NativeEmailImapRead<F, D> {
    pub fn from_existing_transport(factory: F, decoder: D) -> Self {
        Self { factory, decoder }
    }
}

fn selected_uids(raw: &[u8], limit: u64) -> Result<Vec<u32>, ()> {
    let ids = raw.split(u8::is_ascii_whitespace).filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    // Legacy bytes.split()[-limit:] includes everything when limit=0.
    let count = usize::try_from(limit).unwrap_or(usize::MAX);
    let start = if count == 0 { 0 } else { ids.len().saturating_sub(count) };
    ids[start..].iter().rev().map(|token| {
        if !token.iter().all(u8::is_ascii_digit) {
            return Err(());
        }
        let uid = std::str::from_utf8(token).map_err(|_| ())?.parse::<u32>().map_err(|_| ())?;
        if uid == 0 { Err(()) } else { Ok(uid) }
    }).collect()
}

fn with_session<F, D, T>(
    factory: &mut F,
    decoder: &mut D,
    action: impl FnOnce(&mut F::Connection, &mut D) -> Result<T, EmailImapError<F::Error, D::Error>>,
) -> Result<T, EmailImapError<F::Error, D::Error>>
where
    F: BoundEmailImapFactory,
    D: EmailRfc822Decoder,
{
    let mut client = factory.open().map_err(EmailImapError::Transport)?;
    let result = action(&mut client, decoder);
    // Exact Python finally: logout even on search/fetch/parser failures, and
    // a logout error supersedes the pending result.
    client.logout().map_err(EmailImapError::Transport)?;
    result
}

impl<F, D> EmailReadEffects for NativeEmailImapRead<F, D>
where
    F: BoundEmailImapFactory,
    D: EmailRfc822Decoder,
{
    type Date = String;
    type Error = EmailImapError<F::Error, D::Error>;

    fn fetch_page(&mut self, request: EmailPageRequest) -> Result<Vec<EmailHistoryRow<String>>, Self::Error> {
        with_session(&mut self.factory, &mut self.decoder, |client, decoder| {
            // The legacy adapter does not branch on SELECT status; actual
            // protocol exceptions propagate, search must explicitly be OK.
            client.select_inbox().map_err(EmailImapError::Transport)?;
            let search = client.search_all_uids().map_err(EmailImapError::Transport)?;
            if search.status != ImapStatus::Ok {
                return Err(EmailImapError::SearchFailed(search.status));
            }
            let ids = selected_uids(search.first.as_deref().unwrap_or_default(), request.limit)
                .map_err(|_| EmailImapError::InvalidUid)?;
            let mut rows = Vec::new();
            for uid in ids {
                let fetch = client.fetch_rfc822(uid).map_err(EmailImapError::Transport)?;
                if fetch.status != ImapStatus::Ok || fetch.first_is_none {
                    continue;
                }
                if let Some(raw) = fetch.first_literal {
                    rows.push(decoder.decode(uid, &raw).map_err(EmailImapError::Decode)?);
                }
            }
            Ok(rows)
        })
    }

    fn fetch_one(&mut self, request: EmailOneRequest) -> Result<Option<EmailHistoryRow<String>>, Self::Error> {
        with_session(&mut self.factory, &mut self.decoder, |client, decoder| {
            client.select_inbox().map_err(EmailImapError::Transport)?;
            let fetch = client.fetch_rfc822(request.uid).map_err(EmailImapError::Transport)?;
            if fetch.status != ImapStatus::Ok {
                return Ok(None);
            }
            fetch.first_literal.map(|raw| decoder.decode(request.uid, &raw).map_err(EmailImapError::Decode)).transpose()
        })
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::{cell::RefCell, rc::Rc};
    use userio_core::native_email_read::{NativeEmailRead, EmailSdkRead};

    struct FakeFactory {
        row: Value,
        calls: Rc<RefCell<Vec<String>>>,
    }
    struct FakeClient {
        row: Value,
        calls: Rc<RefCell<Vec<String>>>,
    }
    impl BoundEmailImapFactory for FakeFactory {
        type Error = &'static str;
        type Connection = FakeClient;
        fn open(&mut self) -> Result<Self::Connection, Self::Error> {
            self.calls.borrow_mut().push("open".into());
            Ok(FakeClient { row:self.row.clone(), calls:Rc::clone(&self.calls) })
        }
    }
    fn parse_status(value: Option<&str>) -> ImapStatus {
        match value {
            Some("NO") => ImapStatus::No,
            Some("BAD") => ImapStatus::Bad,
            _ => ImapStatus::Ok,
        }
    }
    impl BoundEmailImapConnection for FakeClient {
        type Error = &'static str;
        fn select_inbox(&mut self) -> Result<ImapStatus, Self::Error> {
            self.calls.borrow_mut().push("select".into());
            Ok(ImapStatus::Ok)
        }
        fn search_all_uids(&mut self) -> Result<UidSearchReply, Self::Error> {
            self.calls.borrow_mut().push("search".into());
            Ok(UidSearchReply {
                status: parse_status(self.row["search_status"].as_str()),
                first: self.row["uids"].as_str().map(|s| s.as_bytes().to_vec()),
            })
        }
        fn fetch_rfc822(&mut self, uid: u32) -> Result<Rfc822Reply, Self::Error> {
            self.calls.borrow_mut().push(format!("fetch:{uid}"));
            let row = &self.row["rows"][uid.to_string()];
            Ok(Rfc822Reply {
                status:parse_status(row["status"].as_str()),
                first_is_none:row["first_is_none"].as_bool().unwrap_or(false),
                first_literal:row["literal"].as_str().map(|s| s.as_bytes().to_vec()),
            })
        }
        fn logout(&mut self) -> Result<(), Self::Error> {
            self.calls.borrow_mut().push("logout".into());
            if self.row["logout_error"].as_bool().unwrap_or(false) { Err("fixture logout") } else { Ok(()) }
        }
    }
    struct FakeMime;
    impl EmailRfc822Decoder for FakeMime {
        type Error = &'static str;
        fn decode(&mut self, uid: u32, raw: &[u8]) -> Result<EmailHistoryRow<String>, Self::Error> {
            assert!(raw.ends_with(b"fixture body"));
            Ok(EmailHistoryRow {
                uid, sender:"fixture@example.invalid".into(), body:"fixture body".into(),
                message_id:"<fixture-id>".into(), reply_to_message_id:Some("<fixture-parent>".into()),
                date:None, attachments:vec![],
            })
        }
    }

    #[test]
    fn exact_existing_imap_page_and_one_order_skip_and_logout() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("../tests/fixtures/email_imap_read_v1.json")).unwrap();
        for row in cases {
            let calls = Rc::new(RefCell::new(Vec::new()));
            let mut effect = NativeEmailImapRead::from_existing_transport(
                FakeFactory {row:row.clone(), calls:Rc::clone(&calls)}, FakeMime,
            );
            let got = if row["mode"] == "page" {
                effect.fetch_page(EmailPageRequest {limit:row["limit"].as_u64().unwrap()})
                    .map(|messages| serde_json::json!(messages.iter().map(|m| m.uid).collect::<Vec<_>>()))
            } else {
                effect.fetch_one(EmailOneRequest {uid:row["uid"].as_u64().unwrap() as u32})
                    .map(|message| serde_json::json!(message.map(|m| m.uid)))
            };
            match row["error"].as_str() {
                Some("IMAP search failed: NO") => assert_eq!(got, Err(EmailImapError::SearchFailed(ImapStatus::No))),
                Some("fixture logout") => assert_eq!(got, Err(EmailImapError::Transport("fixture logout"))),
                Some(_) => panic!("unknown fixture error"),
                None => assert_eq!(got.unwrap(), row["expected"]),
            }
            assert_eq!(serde_json::json!(&*calls.borrow()), row["calls"]);
        }
    }

    struct RejectingFixtureMime;

    impl EmailRfc822Decoder for RejectingFixtureMime {
        type Error = &'static str;

        fn decode(&mut self, uid: u32, raw: &[u8]) -> Result<EmailHistoryRow<String>, Self::Error> {
            if raw == b"synthetic decoder rejection" {
                return Err("fixture decode");
            }
            FakeMime.decode(uid, raw)
        }
    }

    #[test]
    fn decoder_error_logs_out_and_next_independent_read_succeeds() {
        let row: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/email_imap_decode_recovery_v1.json"
        )).unwrap();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut effect = NativeEmailImapRead::from_existing_transport(
            FakeFactory { row: row.clone(), calls: Rc::clone(&calls) },
            RejectingFixtureMime,
        );
        assert_eq!(
            effect.fetch_page(EmailPageRequest { limit: 2 }).unwrap_err(),
            EmailImapError::Decode("fixture decode")
        );
        assert_eq!(serde_json::json!(&*calls.borrow()), row["failed_calls"]);
        calls.borrow_mut().clear();
        let next = effect.fetch_one(EmailOneRequest { uid: 3 }).unwrap().unwrap();
        assert_eq!(next.uid, 3);
        assert_eq!(next.body, "fixture body");
        assert_eq!(serde_json::json!(&*calls.borrow()), row["next_calls"]);
    }

    #[test]
    fn actual_native_sdk_entry_uses_new_imap_effect() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("../tests/fixtures/email_imap_read_v1.json")).unwrap();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut effect = NativeEmailImapRead::from_existing_transport(
            FakeFactory {row:cases[2].clone(), calls:Rc::clone(&calls)}, FakeMime,
        );
        let mut native = NativeEmailRead::from_existing_port(Some(&mut effect)).unwrap();
        let got = native.execute(EmailSdkRead::Message {peer:"fixture@example.invalid", uid:3}).unwrap();
        assert_eq!(got["id"], 3);
        assert_eq!(got["text"], "fixture body");
        assert_eq!(got["provider_reply_to_message_id"], "<fixture-parent>");
        assert_eq!(serde_json::json!(&*calls.borrow()), cases[2]["calls"]);
    }
}
