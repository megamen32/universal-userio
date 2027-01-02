//! Bounded lexical subset of CPython HTMLParser for the existing search renderer.
//! No HTML5 DOM repair, navigation, provider effects or external entities.
//! Unsupported syntax is a refusal, never raw-markup or approximate display.
use crate::search_html_text::{
    html_source_prefix, prepare_search_snippet, visible_text, HtmlAttribute, HtmlEvent, TokenizedHtmlPrefix,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnsupportedHtml;

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Start(String, Vec<(String, Option<String>)>, bool),
    End(String),
    Data(String),
}

fn ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b)
}
fn name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b':' | b'_')
}

fn entities(s: &str) -> Result<String, UnsupportedHtml> {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        // CPython's charref grammar cannot start an entity at these
        // delimiters (or end of input). Literal '&' in visible mail text
        // remains text, not an unsupported named/numeric entity.
        if rest.as_bytes().first().is_none_or(|b| {
            matches!(*b, b' ' | b'\t' | b'\n' | 0x0c | b'<' | b'&' | b';')
        }) {
            out.push('&');
            continue;
        }
        let end = rest.find(';').filter(|i| *i <= 24).ok_or(UnsupportedHtml)?;
        let name = &rest[..end];
        let c = match name {
            "amp" | "AMP" => '&',
            "lt" | "LT" => '<',
            "gt" | "GT" => '>',
            "quot" | "QUOT" => '"',
            "apos" => '\'',
            "nbsp" => '\u{a0}',
            "copy" => '\u{a9}',
            "reg" => '\u{ae}',
            "euro" => '\u{20ac}',
            "ndash" => '\u{2013}',
            "mdash" => '\u{2014}',
            "hellip" => '\u{2026}',
            _ if name.starts_with('#') => {
                let digits = &name[1..];
                let (radix, digits) = if digits.starts_with('x') || digits.starts_with('X') {
                    (16, &digits[1..])
                } else {
                    (10, digits)
                };
                if digits.is_empty()
                    || !digits.bytes().all(|b| {
                        if radix == 16 {
                            b.is_ascii_hexdigit()
                        } else {
                            b.is_ascii_digit()
                        }
                    })
                {
                    return Err(UnsupportedHtml);
                }
                let n = u32::from_str_radix(digits, radix).map_err(|_| UnsupportedHtml)?;
                // Python HTML5 replacement table, disallowed controls and
                // noncharacters differ from raw scalar conversion: refuse them.
                if n < 0x20
                    || (0x7f..=0x9f).contains(&n)
                    || (0xfdd0..=0xfdef).contains(&n)
                    || n & 0xffff >= 0xfffe
                {
                    return Err(UnsupportedHtml);
                }
                char::from_u32(n).ok_or(UnsupportedHtml)?
            }
            _ => return Err(UnsupportedHtml),
        };
        out.push(c);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

struct Lexer<'a> {
    s: &'a str,
    i: usize,
}
impl<'a> Lexer<'a> {
    fn byte(&self) -> Option<u8> {
        self.s.as_bytes().get(self.i).copied()
    }
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.rest().starts_with(s) {
            self.i += s.len();
            true
        } else {
            false
        }
    }
    fn spaces(&mut self) -> bool {
        let start = self.i;
        while self.byte().is_some_and(ws) {
            self.i += 1;
        }
        self.i != start
    }
    fn name(&mut self) -> Result<String, UnsupportedHtml> {
        if !self.byte().is_some_and(|c| c.is_ascii_alphabetic()) {
            return Err(UnsupportedHtml);
        }
        let start = self.i;
        while self.byte().is_some_and(name_char) {
            self.i += 1;
        }
        Ok(self.s[start..self.i].to_ascii_lowercase())
    }
    fn value(&mut self, visibility_relevant: bool) -> Result<String, UnsupportedHtml> {
        if let Some(q @ (b'\'' | b'"')) = self.byte() {
            self.i += 1;
            let end = self.rest().find(q as char).ok_or(UnsupportedHtml)?;
            // Only style, aria-hidden and alt values reach the existing
            // visible-text reducer. Lexically consume other quoted values
            // exactly, but never decode/retain tracking URLs or other
            // irrelevant attribute data. Unterminated quotes still refuse.
            let value = if visibility_relevant {
                entities(&self.rest()[..end])?
            } else {
                String::new()
            };
            self.i += end + 1;
            return Ok(value);
        }
        let start = self.i;
        // Narrow unquoted grammar: slash and other ambiguous delimiters refuse.
        while self
            .byte()
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            self.i += 1;
        }
        if self.i == start {
            return Err(UnsupportedHtml);
        }
        Ok(if visibility_relevant {
            self.s[start..self.i].to_owned()
        } else {
            String::new()
        })
    }
    fn start(&mut self) -> Result<Event, UnsupportedHtml> {
        let tag = self.name()?;
        let mut attrs = Vec::new();
        loop {
            let spaced = self.spaces();
            if self.eat("/>") {
                return Ok(Event::Start(tag, attrs, true));
            }
            if self.eat(">") {
                return Ok(Event::Start(tag, attrs, false));
            }
            if !spaced {
                return Err(UnsupportedHtml);
            }
            let name = self.name()?;
            let saved = self.i;
            self.spaces();
            let value = if self.eat("=") {
                self.spaces();
                // 'hidden' is a presence-only flag; no other value influences
                // the renderer. Keep exact entity checks for these three.
                Some(self.value(matches!(name.as_str(), "style" | "aria-hidden" | "alt"))?)
            } else {
                self.i = saved;
                None
            };
            // Do not mistake slash in unquoted value for self-close.
            if value.is_some()
                && self.rest().starts_with("/>")
                && !matches!(self.s.as_bytes()[self.i - 1], b'\'' | b'"')
            {
                return Err(UnsupportedHtml);
            }
            attrs.push((name, value));
        }
    }
}
fn tokenize(s: &str) -> Result<Vec<Event>, UnsupportedHtml> {
    if s.chars().count() > 128_000 || s.contains('\0') {
        return Err(UnsupportedHtml);
    }
    let mut l = Lexer { s, i: 0 };
    let mut events = Vec::new();
    while !l.rest().is_empty() {
        if l.eat("<!--") {
            let end = l.rest().find("-->").ok_or(UnsupportedHtml)?;
            if l.rest()[..end].contains("--") || l.rest()[..end].ends_with('-') {
                return Err(UnsupportedHtml);
            }
            l.i += end + 3;
        } else if l.eat("</") {
            let tag = l.name()?;
            l.spaces();
            if !l.eat(">") {
                return Err(UnsupportedHtml);
            }
            events.push(Event::End(tag));
        } else if l
            .rest()
            .get(..15)
            .is_some_and(|s| s.eq_ignore_ascii_case("<!doctype html>"))
        {
            l.i += 15;
        } else if l.eat("<") {
            let event = l.start()?;
            let raw = match &event {
                Event::Start(tag, _, false) if tag == "script" || tag == "style" => {
                    Some(tag.clone())
                }
                _ => None,
            };
            events.push(event);
            if let Some(tag) = raw {
                // Refuse ambiguous raw closing forms, missing terminators, and
                // any earlier possible closing markup. Exact ASCII case-insensitive
                // terminator only; CDATA content is not entity-decoded.
                let end = l.rest().find("</").ok_or(UnsupportedHtml)?;
                let close = format!("</{tag}>");
                if !l.rest()[end..]
                    .get(..close.len())
                    .is_some_and(|v| v.eq_ignore_ascii_case(&close))
                {
                    return Err(UnsupportedHtml);
                }
                if end > 0 {
                    events.push(Event::Data(l.rest()[..end].to_owned()));
                }
                l.i += end + close.len();
                events.push(Event::End(tag));
            }
        } else {
            let end = l.rest().find('<').unwrap_or(l.rest().len());
            events.push(Event::Data(entities(&l.rest()[..end])?));
            l.i += end;
        }
    }
    Ok(events)
}

/// Actual raw input for the supported subset. All data remains local and
/// lexical bounds/refusal happen before any display projection.
pub(crate) fn prepare_native_search_snippet(
    channel: &str,
    body: &str,
) -> Result<String, UnsupportedHtml> {
    let Some(prefix) = html_source_prefix(channel, body) else {
        return Ok(body.to_owned());
    };
    let owned = tokenize(prefix)?;
    let borrowed = borrowed_events(&owned);
    prepare_search_snippet(
        channel,
        body,
        Some(TokenizedHtmlPrefix {
            source_prefix: prefix,
            events: &borrowed,
        }),
    )
    .map_err(|_| UnsupportedHtml)
}

/// Full decoded HTML body, without search-specific clipping or placeholder.
pub(crate) fn decode_native_visible_html(html: &str) -> Result<String, UnsupportedHtml> {
    let owned = tokenize(html)?;
    Ok(visible_text(&borrowed_events(&owned)))
}

fn borrowed_events(owned: &[Event]) -> Vec<HtmlEvent<'_>> {
    owned.iter()
        .map(|event| match event {
            Event::Start(tag, attrs, self_closing) => HtmlEvent::Start {
                tag,
                attrs: attrs
                    .iter()
                    .map(|(name, value)| HtmlAttribute {
                        name,
                        value: value.as_deref(),
                    })
                    .collect(),
                self_closing: *self_closing,
            },
            Event::End(tag) => HtmlEvent::End(tag),
            Event::Data(data) => HtmlEvent::Data(data),
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    #[test]
    fn exact_existing_fictional_reference_subset() {
        let cases: Vec<Value> = [
            include_str!("../tests/fixtures/search_html_text.json"),
            include_str!("../tests/fixtures/search_html_text_edge_cases.json"),
        ]
        .into_iter()
        .flat_map(|fixture| serde_json::from_str::<Vec<Value>>(fixture).unwrap())
        .collect();
        for case in &cases {
            let result = prepare_native_search_snippet(
                case["channel"].as_str().unwrap(),
                case["body"].as_str().unwrap(),
            );
            if case["name"] == "unicode_case_detector" {
                assert_eq!(result, Err(UnsupportedHtml));
            } else {
                assert_eq!(
                    result.unwrap(),
                    case["rendered"].as_str().unwrap(),
                    "{}",
                    case["name"]
                );
            }
        }
    }
    #[test]
    fn lexical_refusals_never_return_raw_markup() {
        for s in [
            "<div>&notin;</div>",
            "<div>&amp</div>",
            "<div>&#128;</div>",
            "<div><span style='display&colon;none'>private-canary</span></div>",
            "<div><img alt='visible &notin;'></div>",
            "<div><span aria-hidden='tr&notin;ue'>private-canary</span></div>",
            "<div><a href='https://example.invalid/?x=1&y=2>unfinished</a></div>",
            "<div><x a=b/>text</div>",
            "<div><x a='unfinished>",
            "<div>text<script>unclosed",
            "<div><script>x</ script></div>",
            "<div><!-- a -- b -->text</div>",
            "<div><!ENTITY x 'test'></div>",
            "<div><ſpan>x</ſpan></div>",
            "<div>3 < 4</div>",
            "<div>abc\0</div>",
        ] {
            assert_eq!(
                prepare_native_search_snippet("gmail", s),
                Err(UnsupportedHtml),
                "{s}"
            );
        }
    }
    #[test]
    fn additional_synthetic_reference() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/search_html_lexer.json")).unwrap();
        for case in cases.as_array().unwrap() {
            assert_eq!(
                prepare_native_search_snippet("gmail", case["body"].as_str().unwrap()).unwrap(),
                case["rendered"].as_str().unwrap()
            );
        }
    }
}
