//! Legacy Himalaya polling using a fictional already-decoded transport.
#[path = "../src/gmail_poll_adapter.rs"]
mod gmail_poll_adapter;
use gmail_poll_adapter::*;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Call {
    Snapshot,
    Envelopes(Vec<u32>),
    Body(u32),
}

#[derive(Default)]
struct Fixture {
    uids: Vec<u64>,
    deleted: HashSet<u32>,
    ids: HashMap<u32, String>,
    bad: &'static str,
    calls: Vec<Call>,
}
impl Fixture {
    fn new(uids: Vec<u64>) -> Self {
        Self {
            uids,
            ..Self::default()
        }
    }
}

impl GmailPollEffects for Fixture {
    type Error = &'static str;
    fn snapshot(&mut self, _: UidSnapshotRequest) -> Result<DecodedUidSnapshot, Self::Error> {
        self.calls.push(Call::Snapshot);
        Ok(DecodedUidSnapshot {
            uid_mode: self.bad != "sequence",
            uids: self.uids.clone(),
        })
    }

    fn envelopes(
        &mut self,
        request: EnvelopeBatchRequest<'_>,
    ) -> Result<Vec<DecodedEnvelopeRow>, Self::Error> {
        self.calls.push(Call::Envelopes(request.uids.to_vec()));
        let mut rows: Vec<_> = request
            .uids
            .iter()
            .rev()
            .filter(|uid| !self.deleted.contains(*uid))
            .map(|&uid| DecodedEnvelopeRow {
                uid: u64::from(uid),
                envelope: Some(DecodedEnvelope {
                    message_id: self
                        .ids
                        .get(&uid)
                        .cloned()
                        .unwrap_or_else(|| format!("<m{uid}>")),
                    sender: "sender@example.invalid".into(),
                    subject: " Subject ".into(),
                    reply_to: " <parent@example.invalid>".into(),
                }),
            })
            .collect();
        if self.bad == "unexpected" {
            rows.push(DecodedEnvelopeRow {
                uid: 99,
                envelope: None,
            });
        }
        if self.bad == "duplicate" && !rows.is_empty() {
            rows.push(rows[0].clone());
        }
        Ok(rows)
    }

    fn body(&mut self, request: MessageBodyRequest) -> Result<String, Self::Error> {
        self.calls.push(Call::Body(request.uid));
        if self.bad == "body" && request.uid == 3 {
            return Err("fixture body failure");
        }
        Ok(format!("body-{}", request.uid))
    }
}

fn run(
    f: &mut Fixture,
    cursor: Option<&str>,
    limit: i64,
    size: i64,
    known: &[&str],
) -> Result<GmailPollResult, GmailPollError<&'static str>> {
    poll(
        f,
        GmailPollRequest {
            cursor,
            limit,
            snapshot_size: size,
            known_message_ids: known,
            mailbox_address: "fixture@example.invalid",
        },
        || Duration::ZERO,
    )
}

fn ids(r: &GmailPollResult) -> Vec<&str> {
    r.messages
        .iter()
        .map(|message| message.message_id.as_str())
        .collect()
}

#[test]
fn legacy_durable_anchor_and_unordered_envelopes() {
    let mut f = Fixture::new(vec![1, 2, 3]);
    f.ids.insert(1, "<durable-anchor>".into());
    let r = run(
        &mut f,
        Some("deleted-cursor"),
        10,
        100,
        &[" <durable-anchor>"],
    )
    .unwrap();
    assert_eq!(ids(&r), ["m2", "m3"]);
    assert_eq!(r.cursor.as_deref(), Some("m3"));
    assert_eq!(
        f.calls,
        [
            Call::Snapshot,
            Call::Envelopes(vec![3]),
            Call::Envelopes(vec![2, 1]),
            Call::Body(2),
            Call::Body(3)
        ]
    );
}

#[test]
fn known_id_does_not_hide_the_gap_before_the_exact_cursor() {
    let mut f = Fixture::new(vec![1, 2, 3, 4]);
    let r = run(&mut f, Some("m1"), 10, 100, &["m3"]).unwrap();
    assert_eq!(ids(&r), ["m2", "m4"]);
    assert_eq!(r.cursor.as_deref(), Some("m4"));
    assert_eq!(f.calls, [
        Call::Snapshot, Call::Envelopes(vec![4]), Call::Envelopes(vec![3, 2, 1]),
        Call::Body(2), Call::Body(4),
    ]);
    f.calls.clear();
    let r = run(&mut f, r.cursor.as_deref(), 10, 100, &["m2", "m3", "m4"]).unwrap();
    assert!(r.messages.is_empty());
    assert_eq!(r.cursor.as_deref(), Some("m4"));
    assert_eq!(f.calls, [Call::Snapshot, Call::Envelopes(vec![4])]);

    let mut f = Fixture::new(vec![1, 2, 3, 4]);
    let r = run(&mut f, Some("m1"), 1, 100, &["m3"]).unwrap();
    assert_eq!(ids(&r), ["m2"]);
    let r = run(&mut f, r.cursor.as_deref(), 1, 100, &["m2", "m3"]).unwrap();
    assert_eq!(ids(&r), ["m4"]);
}

#[test]
fn missing_cursor_uses_the_first_known_fallback_without_reading_older_bodies() {
    let mut f = Fixture::new(vec![1, 2, 3, 4]);
    let r = run(&mut f, Some("expunged"), 10, 100, &["m3", "m1"]).unwrap();
    assert_eq!(ids(&r), ["m4"]);
    assert_eq!(r.cursor.as_deref(), Some("m4"));
    assert_eq!(f.calls, [
        Call::Snapshot, Call::Envelopes(vec![4]), Call::Envelopes(vec![3, 2, 1]),
        Call::Body(4),
    ]);
}

#[test]
fn a_known_row_cannot_turn_an_incomplete_cursor_scan_into_success() {
    let mut f = Fixture::new(vec![1, 2]);
    let mut ticks = [Duration::ZERO, Duration::ZERO, Duration::from_secs(45)].into_iter();
    let result = poll(
        &mut f,
        GmailPollRequest {
            cursor: Some("m1"),
            limit: 10,
            snapshot_size: 100,
            known_message_ids: &["m2"],
            mailbox_address: "fixture@example.invalid",
        },
        || ticks.next().unwrap(),
    );
    assert_eq!(result, Err(GmailPollError::Deadline));
    assert_eq!(f.calls, [Call::Snapshot, Call::Envelopes(vec![2])]);
}

#[test]
fn legacy_bounded_bootstrap_sorts_dedupes_and_fetches_oldest_selected_first() {
    let mut f = Fixture::new((1..=14).chain([14]).collect());
    let r = run(&mut f, None, 2, 12, &[]).unwrap();
    assert_eq!(ids(&r), ["m3", "m4"]);
    assert_eq!(r.cursor.as_deref(), Some("m4"));
    assert_eq!(
        f.calls,
        [
            Call::Snapshot,
            Call::Envelopes(vec![14]),
            Call::Envelopes((4..=13).rev().collect()),
            Call::Envelopes(vec![3]),
            Call::Body(3),
            Call::Body(4)
        ]
    );
    let mut f = Fixture::new(vec![1, 2]);
    assert_eq!(
        ids(&run(&mut f, None, 10, 100, &["m2"]).unwrap()),
        ["m1", "m2"]
    );
}

#[test]
fn legacy_deleted_head_and_normalized_cursor() {
    let mut f = Fixture::new(vec![1, 2, 3]);
    f.deleted.insert(3);
    let r = run(&mut f, Some("m1"), 10, 100, &[]).unwrap();
    assert_eq!(ids(&r), ["m2"]);
    assert_eq!(r.cursor.as_deref(), Some("m2"));
    let mut f = Fixture::new(vec![1, 2, 3]);
    let r = run(&mut f, Some(" <m3>"), 10, 100, &[]).unwrap();
    assert!(r.messages.is_empty());
    assert_eq!(r.cursor.as_deref(), Some("m3"));
    assert_eq!(f.calls, [Call::Snapshot, Call::Envelopes(vec![3])]);
}

#[test]
fn legacy_folded_id_missing_id_fallback_and_exact_plain_body_fields() {
    let mut f = Fixture::new(vec![1, 2, 3]);
    f.ids.insert(3, " <folded@example.invalid>".into());
    f.ids.insert(2, "".into());
    f.ids.insert(1, "< >".into());
    let r = run(&mut f, None, 10, 100, &[]).unwrap();
    assert_eq!(ids(&r), ["2", "folded@example.invalid"]);
    assert_eq!(r.cursor.as_deref(), Some("folded@example.invalid"));
    let last = r.messages.last().unwrap();
    assert_eq!(last.fetch_id, "3");
    assert_eq!(last.sender, "sender@example.invalid");
    assert_eq!(last.body, "body-3");
    assert_eq!(last.subject, "Subject");
    assert_eq!(last.mailbox_address, "fixture@example.invalid");
    assert_eq!(last.reply_to, "parent@example.invalid");
}

#[test]
fn malformed_snapshot_and_envelopes_refuse_before_body() {
    for (bad, expected) in [
        ("sequence", GmailPollError::InvalidSnapshot),
        ("unexpected", GmailPollError::UnexpectedUid),
        ("duplicate", GmailPollError::UnexpectedUid),
    ] {
        let mut f = Fixture::new(vec![1]);
        f.bad = bad;
        assert_eq!(run(&mut f, Some("m1"), 10, 100, &[]), Err(expected));
        assert!(f.calls.iter().all(|c| !matches!(c, Call::Body(_))));
    }
    let mut f = Fixture::new(vec![1, 2]);
    assert_eq!(
        run(&mut f, Some("absent"), 10, 100, &[]),
        Err(GmailPollError::CursorOutsideSnapshot)
    );
    assert!(f.calls.iter().all(|c| !matches!(c, Call::Body(_))));
}

#[test]
fn budget_is_checked_before_envelopes_and_no_body_on_timeout() {
    let mut f = Fixture::new(vec![1]);
    let mut ticks = [Duration::ZERO, Duration::from_secs(45)].into_iter();
    let r = poll(
        &mut f,
        GmailPollRequest {
            cursor: Some("m1"),
            limit: 10,
            snapshot_size: 100,
            known_message_ids: &[],
            mailbox_address: "fixture@example.invalid",
        },
        || ticks.next().unwrap(),
    );
    assert_eq!(r, Err(GmailPollError::Deadline));
    assert_eq!(f.calls, [Call::Snapshot]);
}

#[test]
fn legacy_selected_body_failure_returns_error_not_partial_cursor() {
    let mut f = Fixture::new(vec![1, 2, 3]);
    f.bad = "body";
    assert_eq!(
        run(&mut f, Some("m1"), 10, 100, &[]),
        Err(GmailPollError::Effect("fixture body failure"))
    );
    assert_eq!(
        f.calls,
        [
            Call::Snapshot,
            Call::Envelopes(vec![3]),
            Call::Envelopes(vec![2, 1]),
            Call::Body(2),
            Call::Body(3)
        ]
    );
}
