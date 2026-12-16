use grammers_tl_types::{enums as e, types as t, Serializable, Deserializable};

pub fn message() -> String {
    match raw_message(None) {
        e::Message::Message(message) => message.message,
        _ => unreachable!(),
    }
}

pub fn raw_message(media: Option<e::MessageMedia>) -> e::Message {
    raw_message_id(media,1)
}
pub fn raw_message_id(media: Option<e::MessageMedia>, id:i32) -> e::Message {
    raw_message_bytes(media,id,e::Peer::User(t::PeerUser { user_id: 1 }))
}
pub fn channel_message_id(media: Option<e::MessageMedia>, id:i32, channel_id:i64) -> e::Message {
    raw_message_bytes(media,id,e::Peer::Channel(t::PeerChannel { channel_id }))
}
fn raw_message_bytes(media: Option<e::MessageMedia>, id:i32, peer:e::Peer) -> e::Message {
    let mut bytes = Vec::new();
    0x7600b9d3u32.serialize(&mut bytes);
    (if media.is_some() { 1i32 << 9 } else { 0 }).serialize(&mut bytes);
    0i32.serialize(&mut bytes);
    id.serialize(&mut bytes);
    peer.serialize(&mut bytes);
    0i32.serialize(&mut bytes);
    "Synthetic message".to_string().serialize(&mut bytes);
    if let Some(media) = media { media.serialize(&mut bytes); }
    e::Message::from_bytes(&bytes).expect("synthetic message parses")
}

fn text(s: &str) -> e::TextWithEntities {
    e::TextWithEntities::Entities(t::TextWithEntities { text: s.into(), entities: vec![] })
}

pub fn poll() -> e::MessageMedia {
    let answer = |s: &str, id: u8| e::PollAnswer::Answer(t::PollAnswer {
        text: text(s), option: vec![id], media: None, added_by: None, date: None,
    });
    let votes = |id: u8, count: i32| e::PollAnswerVoters::Voters(t::PollAnswerVoters {
        chosen: false, correct: false, option: vec![id], voters: Some(count), recent_voters: Some(vec![]),
    });
    let media = e::MessageMedia::Poll(Box::new(t::MessageMediaPoll {
        poll: e::Poll::Poll(t::Poll {
            id: 1, closed: false, public_voters: false, multiple_choice: false, quiz: false,
            open_answers: false, revoting_disabled: false, shuffle_answers: false,
            hide_results_until_close: false, creator: false, subscribers_only: false,
            question: text("Synthetic question?"), answers: vec![answer("Yes", 1), answer("No", 2)],
            close_period: None, close_date: None, countries_iso2: None, hash: 0,
        }),
        results: e::PollResults::Results(Box::new(t::PollResults {
            min: false, has_unread_votes: false, can_view_stats: false,
            results: Some(vec![votes(1, 3), votes(2, 1)]), total_voters: Some(4),
            recent_voters: None, solution: None, solution_entities: None, solution_media: None,
        })), attached_media: None,
    }));
    e::MessageMedia::from_bytes(&media.to_bytes()).expect("synthetic poll parses")
}
pub fn acceptance_poll(missing: bool) -> e::MessageMedia {
    let e::MessageMedia::Poll(mut media) = poll() else { unreachable!() };
    let e::Poll::Poll(ref mut poll) = media.poll;
    poll.id = if missing { 902 } else { 901 };
    let e::TextWithEntities::Entities(ref mut question) = poll.question;
    question.text = "Choose a season?".into();
    let e::PollAnswer::Answer(ref mut first) = poll.answers[0] else { unreachable!() };
    let e::TextWithEntities::Entities(ref mut first_text) = first.text;
    first_text.text = "Spring".into();
    let e::PollAnswer::Answer(ref mut second) = poll.answers[1] else { unreachable!() };
    let e::TextWithEntities::Entities(ref mut second_text) = second.text;
    second_text.text = "Autumn".into();
    let e::PollResults::Results(ref mut results) = media.results;
    if missing {
        results.results = None;
        results.total_voters = None;
    } else {
        let answers = results.results.as_mut().unwrap();
        let e::PollAnswerVoters::Voters(ref mut first) = answers[0];
        first.voters = Some(4);
        let e::PollAnswerVoters::Voters(ref mut second) = answers[1];
        second.voters = Some(5);
        answers.reverse();
        results.total_voters = Some(9);
    }
    e::MessageMedia::Poll(media)
}

pub fn document() -> e::MessageMedia {
    let media = e::MessageMedia::Document(t::MessageMediaDocument {
        nopremium: false, spoiler: false, video: false, round: false, voice: false,
        document: Some(e::Document::Document(t::Document {
            id: 1, access_hash: 0, file_reference: vec![], date: 0, mime_type: "text/plain".into(),
            size: 7, thumbs: None, video_thumbs: None, dc_id: 1,
            attributes: vec![e::DocumentAttribute::Filename(t::DocumentAttributeFilename { file_name: "synthetic.txt".into() })],
        })), alt_documents: None, video_cover: None, video_timestamp: None, ttl_seconds: None,
    });
    e::MessageMedia::from_bytes(&media.to_bytes()).expect("synthetic document parses")
}
