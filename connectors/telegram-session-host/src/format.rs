//! Neutral draft styles to the host's explicit message entities. Offsets are UTF-16 units
//! on both sides; a span that does not fit the text drops all of them and the draft goes
//! out as the same plain text. Formatting never fails a send.
use serde_json::{json, Value as V};

/// The host takes explicit entities in `send_message`.
pub(super) fn host_formats(g: &V) -> bool {
    g["capabilities"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item == "formatting_entities"))
}

fn edges(text: &str) -> Vec<u64> {
    std::iter::once(0)
        .chain(text.chars().scan(0u64, |at, c| {
            *at += c.len_utf16() as u64;
            Some(*at)
        }))
        .collect()
}

fn url(span: &V) -> Option<&str> {
    span["url"].as_str().filter(|u| {
        let rest = u.strip_prefix("https://").or(u.strip_prefix("http://"));
        rest.is_some_and(|r| !r.is_empty()) && !u.chars().any(char::is_whitespace)
    })
}

fn entity(span: &V, edges: &[u64]) -> Option<V> {
    let (offset, length) = (span["offset"].as_u64()?, span["length"].as_u64()?);
    let fits = length > 0 && edges.contains(&offset) && edges.contains(&(offset + length));
    if !fits {
        return None;
    }
    let base = |kind: &str| json!({"kind":kind,"offset":offset,"length":length});
    Some(match span["type"].as_str()? {
        "bold" => base("MessageEntityBold"),
        "italic" => base("MessageEntityItalic"),
        "quote" => {
            json!({"kind":"MessageEntityBlockquote","offset":offset,"length":length,"collapsed":false})
        }
        "link" => {
            json!({"kind":"MessageEntityTextUrl","offset":offset,"length":length,"url":url(span)?})
        }
        _ => return None,
    })
}

/// Host entities for the draft's spans; none when there are none or any is broken.
pub(super) fn entities(text: &str, spans: &V) -> Option<Vec<V>> {
    let spans = spans
        .as_array()
        .filter(|s| !s.is_empty() && s.len() <= 100)?;
    let edges = edges(text);
    spans.iter().map(|span| entity(span, &edges)).collect()
}

/// Send arguments with the draft's styles where the host can show them.
pub(super) fn styled(mut args: V, input: &V, g: &V) -> V {
    let text = input["text"].as_str().unwrap_or_default();
    if let Some(list) = host_formats(g)
        .then(|| entities(text, &input["entities"]))
        .flatten()
    {
        args["formatting_entities"] = json!(list);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "👋 Привет, сайт";

    #[test]
    fn an_emoji_before_a_bold_word_does_not_shift_it() {
        let spans = json!([{"type":"bold","offset":3,"length":6},
            {"type":"link","url":"https://example.org","offset":11,"length":4},
            {"type":"quote","offset":0,"length":15},{"type":"italic","offset":11,"length":4}]);
        assert_eq!(
            entities(TEXT, &spans).unwrap(),
            vec![
                json!({"kind":"MessageEntityBold","offset":3,"length":6}),
                json!({"kind":"MessageEntityTextUrl","offset":11,"length":4,"url":"https://example.org"}),
                json!({"kind":"MessageEntityBlockquote","offset":0,"length":15,"collapsed":false}),
                json!({"kind":"MessageEntityItalic","offset":11,"length":4}),
            ]
        );
    }

    #[test]
    fn a_broken_span_leaves_plain_text() {
        for broken in [
            json!([{"type":"bold","offset":1,"length":2}]),
            json!([{"type":"bold","offset":0,"length":99}]),
            json!([{"type":"spoiler","offset":0,"length":1}]),
            json!([{"type":"link","url":"javascript:x","offset":0,"length":2}]),
            json!([]),
            json!(null),
        ] {
            assert_eq!(entities(TEXT, &broken), None);
        }
    }

    #[test]
    fn an_older_host_gets_the_old_arguments() {
        let input = json!({"text":TEXT,"entities":[{"type":"bold","offset":3,"length":6}]});
        let args = json!({"entity":"42","message":TEXT,"parse_mode":null});
        let old = json!({"capabilities":["rpc","events"]});
        assert_eq!(styled(args.clone(), &input, &old), args);
        let new = json!({"capabilities":["rpc","events","formatting_entities"]});
        assert_eq!(
            styled(args, &input, &new)["formatting_entities"],
            json!([{"kind":"MessageEntityBold","offset":3,"length":6}])
        );
    }
}
