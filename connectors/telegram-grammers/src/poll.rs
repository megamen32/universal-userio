//! Native Telegram poll mapping and readback comparison. No provider I/O.
//! An existing authorized, durable draft dispatch must supply all inputs and
//! correlate its persisted random_id to one message ID before readback.
//! The connector intentionally does not expose a poll capability yet.
use grammers_tl_types::{enums as e, types as t, Serializable};

fn text(value: &str) -> e::TextWithEntities {
    e::TextWithEntities::Entities(t::TextWithEntities { text: value.into(), entities: vec![] })
}

fn label(value: &e::TextWithEntities) -> &str {
    let e::TextWithEntities::Entities(value) = value;
    &value.text
}

/// Consume the validated common poll DTO's fields. The future dispatch must
/// additionally check Telegram's current poll_answers_max/close window and
/// peer capabilities before claiming provider effect. These limits are not
/// inferred from the TL field widths.
pub fn media(
    question: &str, options: &[&str], anonymous: bool, multiple_selection: bool,
    quiz: bool, correct_options: &[usize], close_date: Option<i64>,
) -> Result<t::InputMediaPoll, &'static str> {
    if options.len() < 2 || quiz != !correct_options.is_empty()
        || (!multiple_selection && correct_options.len() > 1)
        || correct_options.windows(2).any(|p| p[0] >= p[1])
        || correct_options.iter().any(|&i| i >= options.len()) {
        return Err("invalid_request");
    }
    let close_date = close_date.map(|v| i32::try_from(v).ok()
        .filter(|&n| n > 0).ok_or("invalid_request")).transpose()?;
    let answers = options.iter().enumerate().map(|(index, option)| {
        // A single opaque byte per answer, distinct and stable in order.
        // This is an encoding limit, not a claim about Telegram's policy.
        let id = u8::try_from(index + 1).map_err(|_| "invalid_request")?;
        Ok(e::PollAnswer::Answer(t::PollAnswer {
            text: text(option), option: vec![id], media: None, added_by: None, date: None,
        }))
    }).collect::<Result<Vec<_>, &'static str>>()?;
    let correct_answers = if quiz {
        Some(correct_options.iter().map(|&index| i32::try_from(index)
            .map_err(|_| "invalid_request")).collect::<Result<Vec<_>, _>>()?)
    } else { None };
    Ok(t::InputMediaPoll {
        poll: e::Poll::Poll(t::Poll {
            id: 0, closed: false, public_voters: !anonymous,
            multiple_choice: multiple_selection, quiz,
            open_answers: false, revoting_disabled: false, shuffle_answers: false,
            hide_results_until_close: false, creator: false, subscribers_only: false,
            question: text(question), answers, close_period: None, close_date,
            countries_iso2: None, hash: 0,
        }),
        correct_answers, attached_media: None, solution: None, solution_entities: None,
        solution_media: None,
    })
}

/// Compare the exact readback in the authorized peer against an existing
/// correlated receipt. This neither derives a receipt from similar text nor
/// accepts another peer/message. Quiz correctness requires positive evidence;
/// omitted result rows or partial summaries cannot prove a quiz was created.
pub fn readback_matches(
    expected: &t::InputMediaPoll, correlated_id: i32,
    expected_peer: &e::Peer, message: &e::Message,
) -> bool {
    let e::Message::Message(message) = message else { return false };
    if correlated_id <= 0 || message.id != correlated_id || !message.out
        || message.peer_id.to_bytes() != expected_peer.to_bytes() {
        return false;
    }
    let Some(e::MessageMedia::Poll(media)) = &message.media else { return false };
    let e::Poll::Poll(expected_poll) = &expected.poll;
    let e::Poll::Poll(actual) = &media.poll;
    if actual.id == 0 || label(&actual.question) != label(&expected_poll.question)
        || actual.public_voters != expected_poll.public_voters
        || actual.multiple_choice != expected_poll.multiple_choice
        || actual.quiz != expected_poll.quiz || actual.close_date != expected_poll.close_date
        || actual.answers.len() != expected_poll.answers.len() {
        return false;
    }
    let mut option_ids = Vec::new();
    for (want, got) in expected_poll.answers.iter().zip(&actual.answers) {
        let (e::PollAnswer::Answer(want), e::PollAnswer::Answer(got)) = (want, got)
            else { return false };
        if label(&want.text) != label(&got.text) || got.option.is_empty()
            || option_ids.contains(&got.option) { return false; }
        option_ids.push(got.option.clone());
    }
    let Some(correct) = &expected.correct_answers else { return !actual.quiz };
    let e::PollResults::Results(results) = &media.results;
    let Some(rows) = &results.results else { return false };
    if results.min || rows.len() != option_ids.len() { return false; }
    for (index, option_id) in option_ids.iter().enumerate() {
        let matching: Vec<_> = rows.iter().filter_map(|row| {
            let e::PollAnswerVoters::Voters(row) = row;
            (&row.option == option_id).then_some(row)
        }).collect();
        if matching.len() != 1
            || matching[0].correct != correct.contains(&(index as i32)) { return false; }
    }
    true
}
