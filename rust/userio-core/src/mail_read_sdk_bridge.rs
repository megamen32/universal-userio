//! Private next-version SDK glue for already-bound mail read effects.
//!
//! The direct SDK returns a list of chats/messages or one optional message.
//! It is not the registered connector-v1 stored-history envelope. The
//! Gmail poll returns the existing typed ingress page, not live SDK history.
//! No route, provider/account selection, or credential/authority construction.

use crate::{
    adapter_read_sdk::{email_sdk_message, email_sdk_summary},
    email_read_adapter::{self, EmailReadEffects},
    gmail_poll_adapter::{
        self, GmailPollEffects, GmailPollError, GmailPollRequest, GmailPollResult,
    },
};
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EmailSdkRead<'a> {
    ListChats,
    History { peer: &'a str, limit: Option<i64> },
    Message { peer: &'a str, uid: u32 },
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum EmailSdkError<E> {
    Unbound,
    Effect(E),
}

/// The port must originate from the existing caller-selected read binding.
/// Absent binding is an explicit unavailable result with no effect, never
/// an empty successful list.
pub(crate) fn read_email_sdk<E: EmailReadEffects<Date = String>>(
    effects: Option<&mut E>,
    request: EmailSdkRead<'_>,
) -> Result<Value, EmailSdkError<E::Error>> {
    let effects = effects.ok_or(EmailSdkError::Unbound)?;
    match request {
        EmailSdkRead::ListChats => email_read_adapter::list_chats(effects)
            .map(|rows| Value::Array(rows.iter().map(email_sdk_summary).collect())),
        EmailSdkRead::History { peer, limit } => {
            email_read_adapter::read_chat(effects, peer, limit)
                .map(|rows| Value::Array(rows.iter().map(email_sdk_message).collect()))
        }
        EmailSdkRead::Message { peer, uid } => email_read_adapter::read_message(effects, peer, uid)
            .map(|row| row.as_ref().map(email_sdk_message).unwrap_or(Value::Null)),
    }
    .map_err(EmailSdkError::Effect)
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum GmailSdkPollError<E> {
    Unbound,
    Poll(GmailPollError<E>),
}

/// The maintained Gmail ingress owns cursor storage and import. This
/// private call just returns the existing poll page to its bound caller.
pub(crate) fn read_gmail_poll<E: GmailPollEffects>(
    effects: Option<&mut E>,
    request: GmailPollRequest<'_>,
    monotonic: impl FnMut() -> Duration,
) -> Result<GmailPollResult, GmailSdkPollError<E::Error>> {
    let effects = effects.ok_or(GmailSdkPollError::Unbound)?;
    gmail_poll_adapter::poll(effects, request, monotonic).map_err(GmailSdkPollError::Poll)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        email_read_adapter::{EmailHistoryRow, EmailOneRequest, EmailPageRequest},
        gmail_poll_adapter::{
            DecodedEnvelope, DecodedEnvelopeRow, DecodedUidSnapshot, EnvelopeBatchRequest,
            MessageBodyRequest, UidSnapshotRequest,
        },
    };

    #[derive(Default)]
    struct MailFixture {
        calls: usize,
        fail: bool,
    }
    impl EmailReadEffects for MailFixture {
        type Date = String;
        type Error = &'static str;
        fn fetch_page(
            &mut self,
            _: EmailPageRequest,
        ) -> Result<Vec<EmailHistoryRow<String>>, Self::Error> {
            self.calls += 1;
            if self.fail {
                Err("fixture error")
            } else {
                Ok(vec![mail_row()])
            }
        }
        fn fetch_one(
            &mut self,
            _: EmailOneRequest,
        ) -> Result<Option<EmailHistoryRow<String>>, Self::Error> {
            self.calls += 1;
            if self.fail {
                Err("fixture error")
            } else {
                Ok(Some(mail_row()))
            }
        }
    }
    fn mail_row() -> EmailHistoryRow<String> {
        EmailHistoryRow {
            uid: 7,
            sender: "fixture".into(),
            body: "sample".into(),
            message_id: "<sample>".into(),
            reply_to_message_id: None,
            date: Some("2026-01-01T00:00:00+00:00".into()),
            attachments: vec![],
        }
    }

    #[test]
    fn actual_email_sdk_read_preserves_array_optional_and_error_results() {
        let mut f = MailFixture::default();
        assert_eq!(
            read_email_sdk::<MailFixture>(None, EmailSdkRead::ListChats),
            Err(EmailSdkError::Unbound)
        );
        assert_eq!(f.calls, 0);
        let list = read_email_sdk(Some(&mut f), EmailSdkRead::ListChats).unwrap();
        assert_eq!(list[0]["id"], "fixture");
        let page = read_email_sdk(
            Some(&mut f),
            EmailSdkRead::History {
                peer: "fixture",
                limit: Some(1),
            },
        )
        .unwrap();
        let one = read_email_sdk(
            Some(&mut f),
            EmailSdkRead::Message {
                peer: "fixture",
                uid: 7,
            },
        )
        .unwrap();
        assert_eq!(page[0], one);
        assert_eq!(one["id"], 7);
        assert_eq!(one["provider_message_id"], "<sample>");
        assert_eq!(one["date"], "2026-01-01T00:00:00+00:00");
        assert_eq!(
            read_email_sdk(
                Some(&mut f),
                EmailSdkRead::Message {
                    peer: "other",
                    uid: 7
                }
            ),
            Ok(Value::Null)
        );
        f.fail = true;
        assert_eq!(
            read_email_sdk(Some(&mut f), EmailSdkRead::ListChats),
            Err(EmailSdkError::Effect("fixture error"))
        );
        assert_eq!(f.calls, 5);
    }

    #[derive(Default)]
    struct GmailFixture {
        fail: bool,
        calls: Vec<&'static str>,
    }
    impl GmailPollEffects for GmailFixture {
        type Error = &'static str;
        fn snapshot(&mut self, _: UidSnapshotRequest) -> Result<DecodedUidSnapshot, Self::Error> {
            self.calls.push("snapshot");
            if self.fail {
                Err("fixture error")
            } else {
                Ok(DecodedUidSnapshot {
                    uid_mode: true,
                    uids: vec![1],
                })
            }
        }
        fn envelopes(
            &mut self,
            request: EnvelopeBatchRequest<'_>,
        ) -> Result<Vec<DecodedEnvelopeRow>, Self::Error> {
            self.calls.push("envelopes");
            assert_eq!(request.uids, [1]);
            Ok(vec![DecodedEnvelopeRow {
                uid: 1,
                envelope: Some(DecodedEnvelope {
                    message_id: "<fixture>".into(),
                    sender: "fictional".into(),
                    subject: "sample".into(),
                    reply_to: "".into(),
                }),
            }])
        }
        fn body(&mut self, request: MessageBodyRequest) -> Result<String, Self::Error> {
            self.calls.push("body");
            assert_eq!(request.uid, 1);
            Ok("fictional body".into())
        }
    }

    #[test]
    fn gmail_unbound_and_failed_poll_never_begin_clock_or_return_cursor() {
        let request = GmailPollRequest {
            cursor: Some("fixture"),
            limit: 10,
            snapshot_size: 100,
            known_message_ids: &[],
            mailbox_address: "fixture@example.invalid",
        };
        assert_eq!(
            read_gmail_poll::<GmailFixture>(None, request, || panic!("unbound clock")),
            Err(GmailSdkPollError::Unbound)
        );
        let mut f = GmailFixture {
            fail: true,
            calls: vec![],
        };
        assert_eq!(
            read_gmail_poll(Some(&mut f), request, || panic!("failed snapshot clock")),
            Err(GmailSdkPollError::Poll(GmailPollError::Effect(
                "fixture error"
            )))
        );
        assert_eq!(f.calls, ["snapshot"]);
        let mut f = GmailFixture::default();
        let page = read_gmail_poll(
            Some(&mut f),
            GmailPollRequest {
                cursor: None,
                ..request
            },
            || Duration::ZERO,
        )
        .unwrap();
        assert_eq!(page.cursor.as_deref(), Some("fixture"));
        assert_eq!(page.messages[0].body, "fictional body");
        assert_eq!(f.calls, ["snapshot", "envelopes", "body"]);
    }
}
