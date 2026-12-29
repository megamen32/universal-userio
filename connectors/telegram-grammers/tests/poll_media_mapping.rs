//! Tests the unregistered poll mapper using only a synthetic Invoker.
//! No session, credentials, connector endpoint, external network or journal.
#[path = "../src/poll.rs"]
mod poll;
#[path = "fixtures.rs"]
mod fixtures;

use grammers_tl_types::{enums as e, functions as f, types as t, Deserializable,
    Identifiable, RemoteCall, Serializable};
use opentele2_grammers::client::Invoker;
use std::sync::atomic::{AtomicUsize, Ordering};

const RANDOM: i64 = 123456;
const MESSAGE_ID: i32 = 77;

fn native_media() -> t::InputMediaPoll {
    poll::media("Choose?", &["Весна", "Autumn"], true, true, true, &[0, 1],
        Some(2_000_000_000)).unwrap()
}

fn peer() -> e::Peer { e::Peer::User(t::PeerUser { user_id: 1 }) }

struct Fake(AtomicUsize);

impl Invoker for Fake {
    async fn invoke<R: RemoteCall + Sync>(&self, request: &R)
        -> Result<R::Return, grammers_mtsender::InvocationError> {
        let bytes = request.to_bytes();
        assert_eq!(u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            f::messages::SendMedia::CONSTRUCTOR_ID);
        let send = f::messages::SendMedia::from_bytes(&bytes[4..]).unwrap();
        assert_eq!(send.random_id, RANDOM);
        assert!(send.message.is_empty());
        assert!(send.schedule_date.is_none());
        let e::InputMedia::Poll(media) = send.media else { panic!("native poll expected") };
        let expected = native_media();
        assert_eq!(media.to_bytes(), expected.to_bytes());
        self.0.fetch_add(1, Ordering::SeqCst);
        let update = e::Updates::Updates(t::Updates {
            updates: vec![e::Update::MessageId(t::UpdateMessageId {
                id: MESSAGE_ID, random_id: RANDOM,
            })], users: vec![], chats: vec![], date: 0, seq: 0,
        });
        R::Return::from_bytes(&update.to_bytes()).map_err(Into::into)
    }
}

fn message(expected: &t::InputMediaPoll, id: i32) -> e::Message {
    let e::MessageMedia::Poll(mut media) = fixtures::poll() else { unreachable!() };
    media.poll = expected.poll.clone();
    let e::Poll::Poll(ref mut native) = media.poll;
    native.id = 901;
    let e::PollResults::Results(ref mut results) = media.results;
    results.min = false;
    results.results = Some(native.answers.iter().enumerate().map(|(i, row)| {
        let e::PollAnswer::Answer(answer) = row else { unreachable!() };
        e::PollAnswerVoters::Voters(t::PollAnswerVoters {
            chosen: false, correct: expected.correct_answers.as_ref()
                .is_some_and(|indices| indices.contains(&(i as i32))),
            option: answer.option.clone(), voters: Some(0), recent_voters: Some(vec![]),
        })
    }).collect());
    let e::Message::Message(mut message) = fixtures::raw_message_id(
        Some(e::MessageMedia::Poll(media)), id) else { unreachable!() };
    message.out = true;
    e::Message::Message(message)
}

#[tokio::test]
async fn fake_send_media_serializes_native_quiz_and_correlated_readback() {
    let fake = Fake(AtomicUsize::new(0));
    let expected = native_media();
    // Only the test assembles an RPC. Production invokes through the existing
    // claimed draft boundary after it has supplied the durable random ID.
    let updates = fake.invoke(&f::messages::SendMedia {
        silent: false, background: false, clear_draft: false, noforwards: false,
        update_stickersets_order: false, invert_media: false, allow_paid_floodskip: false,
        peer: e::InputPeer::User(t::InputPeerUser { user_id: 1, access_hash: 2 }),
        reply_to: None, media: expected.clone().into(), message: String::new(),
        random_id: RANDOM, reply_markup: None, entities: None, schedule_date: None,
        schedule_repeat_period: None, send_as: None, quick_reply_shortcut: None,
        effect: None, allow_paid_stars: None, suggested_post: None,
    }).await.unwrap();
    let e::Updates::Updates(updates) = updates else { panic!("synthetic receipt absent") };
    let [e::Update::MessageId(receipt)] = updates.updates.as_slice()
        else { panic!("one correlated receipt expected") };
    assert_eq!(receipt.random_id, RANDOM);
    assert_eq!(fake.0.load(Ordering::SeqCst), 1);
    let read = message(&expected, receipt.id);
    assert!(poll::readback_matches(&expected, receipt.id, &peer(), &read));
    assert!(!poll::readback_matches(&expected, receipt.id + 1, &peer(), &read));
    assert!(!poll::readback_matches(&expected, receipt.id,
        &e::Peer::User(t::PeerUser { user_id: 9 }), &read));
}

#[test]
fn normal_poll_flags_and_no_quiz_metadata_or_deadline() {
    let media = poll::media("Question?", &["A", "B"], false, false, false, &[], None).unwrap();
    let e::Poll::Poll(native) = &media.poll;
    assert!(native.public_voters);
    assert!(!native.multiple_choice);
    assert!(!native.quiz);
    assert!(native.close_date.is_none());
    assert!(media.correct_answers.is_none());
    let read = message(&media, MESSAGE_ID);
    assert!(poll::readback_matches(&media, MESSAGE_ID, &peer(), &read));
    assert!(poll::media("Q", &["A", "B"], true, false, true, &[2], None).is_err());
    assert!(poll::media("Q", &["A", "B"], true, false, false, &[],
        Some(i64::MAX)).is_err());
}

#[test]
fn quiz_readback_requires_exact_flags_choices_and_deadline() {
    let expected = native_media();
    let read = message(&expected, MESSAGE_ID);
    let alter = |mut read: e::Message, mode: usize| {
        let e::Message::Message(ref mut message) = read else { unreachable!() };
        let Some(e::MessageMedia::Poll(media)) = &mut message.media else { unreachable!() };
        let e::Poll::Poll(ref mut actual) = media.poll;
        let e::PollResults::Results(ref mut results) = media.results;
        match mode {
            0 => actual.public_voters = true,
            1 => actual.multiple_choice = false,
            2 => actual.close_date = None,
            3 => actual.answers.swap(0, 1),
            4 => results.results = None,
            5 => results.min = true,
            6 => { let e::PollAnswerVoters::Voters(ref mut row) =
                results.results.as_mut().unwrap()[0]; row.correct = false; },
            _ => unreachable!(),
        }
        read
    };
    for mode in 0..7 {
        assert!(!poll::readback_matches(&expected, MESSAGE_ID, &peer(),
            &alter(read.clone(), mode)));
    }
}
