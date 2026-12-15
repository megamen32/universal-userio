use grammers_tl_types::enums as e;
use serde_json::{json, Value};

fn text(value: &e::TextWithEntities) -> &str {
    let e::TextWithEntities::Entities(value) = value;
    &value.text
}

pub fn media(value: &e::MessageMedia) -> Value {
    match value {
        e::MessageMedia::Poll(media) => {
            let e::Poll::Poll(poll) = &media.poll;
            let e::PollResults::Results(results) = &media.results;
            let options: Vec<_> = poll.answers.iter().filter_map(|answer| {
                let e::PollAnswer::Answer(answer) = answer else { return None };
                let votes = results.results.as_ref().and_then(|items| items.iter().find_map(|item| {
                    let e::PollAnswerVoters::Voters(item) = item;
                    (item.option == answer.option).then_some(item.voters).flatten()
                }));
                Some(json!({"text":text(&answer.text),"votes":votes}))
            }).collect();
            json!({"question":text(&poll.question),"options":options,"total_voters":results.total_voters})
        }
        e::MessageMedia::Document(media) => match &media.document {
            Some(e::Document::Document(document)) => {
                let filename = document.attributes.iter().find_map(|a| match a {
                    e::DocumentAttribute::Filename(f) => Some(&f.file_name), _ => None,
                });
                json!({"filename":filename,"mime_type":document.mime_type,"size":document.size})
            }
            _ => Value::Null,
        },
        _ => Value::Null,
    }
}
