//! Pure accessible HTML text reduction used by search._hit for retained mail.
//! Python HTMLParser lexical/tokenization parity is an explicit trusted input
//! boundary. This module never parses raw markup approximately, visits URLs,
//! performs network/provider operations, imports content, or grants access.

const HTML_LIMIT: usize = 128_000;
const EMPTY_HTML: &str = "HTML-письмо — откройте исходник";

#[derive(Debug)]
pub(crate) struct HtmlAttribute<'a> {
    pub(crate) name: &'a str,
    pub(crate) value: Option<&'a str>,
}

#[derive(Debug)]
pub(crate) enum HtmlEvent<'a> {
    Start { tag: &'a str, attrs: Vec<HtmlAttribute<'a>>, self_closing: bool },
    End(&'a str),
    Data(&'a str),
}

/// Evidence from a trusted Python-compatible lexer, not a caller assertion.
/// Entity decoding and case-normalized tag/attribute names remain the lexer's
/// responsibility. Supplying the prefix binds the evidence to the exact input;
/// it does not independently prove that the events came from a real lexer.
pub(crate) struct TokenizedHtmlPrefix<'a> {
    pub(crate) source_prefix: &'a str,
    pub(crate) events: &'a [HtmlEvent<'a>],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SearchSnippetError {
    TokenizerRequired,
    TokenizerInputMismatch,
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

// Python re.I for the ASCII tag literals also includes these case-equivalents.
fn python_ascii_case(c: char) -> char {
    match c {
        '\u{130}' | '\u{131}' => 'i',
        '\u{17f}' => 's',
        '\u{212a}' => 'k',
        _ => c.to_ascii_lowercase(),
    }
}

fn looks_like_html(body: &str) -> bool {
    // Exact shape of search.py's <(?:!doctype|html|head|body|div|p|table|span)
    // followed by whitespace or >. Not a general HTML parser.
    const TAGS: [&str; 8] = ["!doctype", "html", "head", "body", "div", "p", "table", "span"];
    body.match_indices('<').any(|(offset, _)| {
        let rest = &body[offset + 1..];
        TAGS.iter().any(|tag| {
            let mut chars = rest.chars();
            if tag.chars().any(|expected| chars.next().map(python_ascii_case) != Some(expected)) {
                return false;
            }
            chars.next().is_some_and(|c| c == '>' || python_space(c))
        })
    })
}

/// The exact raw prefix the existing Gmail search display path tokenizes.
pub(crate) fn html_source_prefix<'a>(channel: &str, body: &'a str) -> Option<&'a str> {
    if channel != "gmail" || !looks_like_html(body) {
        return None;
    }
    let end = body.char_indices().nth(HTML_LIMIT).map_or(body.len(), |(idx, _)| idx);
    Some(&body[..end])
}

fn block(tag: &str) -> bool {
    matches!(tag, "address" | "article" | "aside" | "blockquote" | "div" | "footer"
        | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "li" | "main"
        | "nav" | "p" | "pre" | "section" | "table" | "td" | "th" | "tr" | "ul" | "ol")
}
fn void(tag: &str) -> bool {
    matches!(tag, "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input"
        | "link" | "meta" | "param" | "source" | "track" | "wbr")
}
fn ignored(tag: &str) -> bool {
    matches!(tag, "head" | "script" | "style" | "svg" | "template")
}
fn attr<'a>(attrs: &'a [HtmlAttribute<'a>], name: &str) -> Option<&'a str> {
    // Python dict comprehension retains the final duplicate attribute.
    attrs.iter().rev().find(|a| a.name.to_lowercase() == name)
        .map(|a| a.value.unwrap_or(""))
}

fn start(tag: &str, attrs: &[HtmlAttribute<'_>], depth: &mut usize, text: &mut String) {
    let style: String = attr(attrs, "style").unwrap_or("").chars()
        .filter(|c| !python_space(*c)).flat_map(char::to_lowercase).collect();
    let hidden = ignored(tag)
        || attr(attrs, "hidden").is_some()
        || attr(attrs, "aria-hidden").unwrap_or("").trim_matches(python_space).to_lowercase() == "true"
        || ["display:none", "visibility:hidden", "mso-hide:all"].iter().any(|v| style.contains(*v));
    if *depth > 0 {
        if !void(tag) { *depth += 1; }
        return;
    }
    if hidden {
        if !void(tag) { *depth = 1; }
        return;
    }
    if tag == "br" || block(tag) { text.push('\n'); }
    if tag == "img" {
        let alt = attr(attrs, "alt").unwrap_or("").trim_matches(python_space);
        if !alt.is_empty() { text.push_str(alt); text.push('\n'); }
    }
}

fn python_line_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}' | '\u{1d}'
        | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

pub(crate) fn normalize_text(raw: &str) -> String {
    // Python replaces NBSP, splitlines, collapses ASCII horizontal whitespace
    // and strips each line before joining nonempty lines.
    let mut result = String::new();
    for line in raw.split(python_line_break) {
        let mut collapsed = String::new();
        let mut space = false;
        for c in line.chars() {
            if matches!(c, '\t' | ' ' | '\u{a0}' | '\u{c}' | '\u{b}') {
                if !space { collapsed.push(' '); space = true; }
            } else {
                collapsed.push(c);
                space = false;
            }
        }
        let line = collapsed.trim_matches(python_space);
        if !line.is_empty() {
            if !result.is_empty() { result.push('\n'); }
            result.push_str(line);
        }
    }
    result
}

/// Existing _AccessibleHTMLText event semantics, including the tolerant
/// ignored-depth behaviour for mismatched end tags. No DOM repair/reordering.
pub(crate) fn accessible_text(events: &[HtmlEvent<'_>]) -> String {
    normalize_text(&visible_text(events))
}

/// Shared raw visible chunks, before caller-specific normalization.
pub(crate) fn visible_text(events: &[HtmlEvent<'_>]) -> String {
    let mut text = String::new();
    let mut depth = 0usize;
    for event in events {
        match event {
            HtmlEvent::Start { tag, attrs, self_closing } => {
                let prior = depth;
                start(tag, attrs, &mut depth, &mut text);
                if *self_closing && depth > prior { depth -= 1; }
            }
            HtmlEvent::End(tag) => {
                if depth > 0 { depth -= 1; }
                else if block(tag) { text.push('\n'); }
            }
            HtmlEvent::Data(data) => {
                if depth == 0 { text.push_str(data); }
            }
        }
    }
    text
}

/// Prepare the full rendered snippet before the existing 300-codepoint clip.
/// Raw HTML is never returned on missing/mismatched tokenizer evidence.
pub(crate) fn prepare_search_snippet(
    channel: &str, body: &str, tokenized: Option<TokenizedHtmlPrefix<'_>>,
) -> Result<String, SearchSnippetError> {
    let Some(prefix) = html_source_prefix(channel, body) else {
        return Ok(body.to_owned());
    };
    let tokenized = tokenized.ok_or(SearchSnippetError::TokenizerRequired)?;
    if tokenized.source_prefix != prefix {
        return Err(SearchSnippetError::TokenizerInputMismatch);
    }
    let text = accessible_text(tokenized.events);
    Ok(if text.is_empty() { EMPTY_HTML.to_owned() } else { text })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn events(value: &Value) -> Vec<HtmlEvent<'_>> {
        value.as_array().unwrap().iter().map(|event| match event["kind"].as_str().unwrap() {
            "start" | "self_closing" => HtmlEvent::Start {
                tag: event["tag"].as_str().unwrap(),
                attrs: event["attrs"].as_array().unwrap().iter().map(|pair| HtmlAttribute {
                    name: pair[0].as_str().unwrap(), value: pair[1].as_str(),
                }).collect(),
                self_closing: event["kind"] == "self_closing",
            },
            "end" => HtmlEvent::End(event["tag"].as_str().unwrap()),
            "data" => HtmlEvent::Data(event["text"].as_str().unwrap()),
            _ => panic!("unknown synthetic event"),
        }).collect()
    }

    #[test]
    fn exact_existing_python_html_event_and_search_text_reference() {
        let cases: Vec<Value> = [
            include_str!("../tests/fixtures/search_html_text.json"),
            include_str!("../tests/fixtures/search_html_text_edge_cases.json"),
        ]
        .into_iter()
        .flat_map(|fixture| serde_json::from_str::<Vec<Value>>(fixture).unwrap())
        .collect();
        for case in &cases {
            let channel = case["channel"].as_str().unwrap();
            let body = case["body"].as_str().unwrap();
            let prefix = html_source_prefix(channel, body);
            assert_eq!(prefix.is_some(), case["is_html"].as_bool().unwrap(), "{}", case["name"]);
            let events = events(&case["events"]);
            let rendered = prepare_search_snippet(channel, body, prefix.map(|source_prefix|
                TokenizedHtmlPrefix { source_prefix, events: &events })).unwrap();
            assert_eq!(rendered, case["rendered"].as_str().unwrap(), "{}", case["name"]);
        }
    }

    #[test]
    fn detected_html_never_falls_back_to_unrendered_markup() {
        let body = format!("<div>{}before</div>", "я".repeat(HTML_LIMIT));
        let prefix = html_source_prefix("gmail", &body).unwrap();
        assert_eq!(prefix.chars().count(), HTML_LIMIT);
        assert_eq!(prepare_search_snippet("gmail", &body, None),
                   Err(SearchSnippetError::TokenizerRequired));
        assert_eq!(prepare_search_snippet("gmail", &body,
            Some(TokenizedHtmlPrefix { source_prefix: &body, events: &[] })),
            Err(SearchSnippetError::TokenizerInputMismatch));
    }
}
