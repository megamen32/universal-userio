//! A bounded lexical recognizer for canonical already-decoded sender display
//! strings. This is not a general RFC address parser or an authorization
//! check. Complex or ambiguous forms are explicitly unavailable rather than
//! approximated. No case folding, IDNA conversion or identity selection.
use crate::{
    native_himalaya_read::{HimalayaDisplayDecodeError, HimalayaDisplayDecoder},
    search_provider_link::python312_alnum,
};
use unicode_general_category::{get_general_category, GeneralCategory};

fn header_space(ch: char) -> bool { matches!(ch, ' ' | '\t') }

fn mark(ch: char) -> bool {
    use GeneralCategory::*;
    matches!(get_general_category(ch), NonspacingMark | SpacingMark | EnclosingMark)
}

fn local_atom_char(ch: char) -> bool {
    if ch.is_ascii() {
        ch.is_ascii_alphanumeric() || "!#$%&'*+-/=?^_`{|}~".contains(ch)
    } else {
        python312_alnum(ch) || mark(ch)
    }
}

fn local_part(value: &str) -> bool {
    value.split('.').all(|atom| {
        !atom.is_empty() && !atom.chars().next().is_some_and(mark)
            && atom.chars().all(local_atom_char)
    })
}

fn domain_part(value: &str) -> bool {
    value.split('.').all(|label| {
        label.chars().next().is_some_and(python312_alnum)
            && !label.ends_with('-')
            && label.chars().all(|ch| python312_alnum(ch) || mark(ch) || ch == '-')
    })
}

fn literal_label_char(ch: char) -> bool {
    if header_space(ch) { return true; }
    !ch.is_control() && !ch.is_whitespace()
        && get_general_category(ch) != GeneralCategory::Format
        && !matches!(ch, '(' | ')' | '<' | '>' | '@' | ',' | ';' | ':' | '\\' | '"' | '[' | ']')
}

/// Recognize the supported lexical subset of the existing parseaddr display
/// step: a simple addr-spec, or an optional literal unquoted label and one
/// angle-delimited addr-spec. Preserve exact Unicode and case. ASCII header
/// blank returns None so the existing port's original-label fallback remains
/// unchanged. Folded, quoted, grouped, comment, multiple and invalid forms
/// require a compatible full decoder, never a guess.
pub fn canonical_sender_address(sender: &str) -> Result<Option<String>, HimalayaDisplayDecodeError> {
    if sender.chars().all(|ch| matches!(ch, ' ' | '\t' | '\r' | '\n')) {
        return Ok(None);
    }
    let sender = sender.trim_matches(header_space);
    let address = if let Some((label, rest)) = sender.split_once('<') {
        if !label.trim_matches(header_space).chars().all(literal_label_char) {
            return Err(HimalayaDisplayDecodeError);
        }
        rest.strip_suffix('>').ok_or(HimalayaDisplayDecodeError)?.trim_matches(header_space)
    } else {
        sender
    };
    let (local, domain) = address.split_once('@').ok_or(HimalayaDisplayDecodeError)?;
    if !local_part(local) || !domain_part(domain) {
        return Err(HimalayaDisplayDecodeError);
    }
    Ok(Some(address.to_owned()))
}

/// A concrete decoder for the native port's canonical-sender/plain-body
/// subset. HTML requires the separate compatible lexical decoder; never
/// return raw markup or claim HTML readiness from a string heuristic.
#[derive(Default)]
pub struct CanonicalPlainHimalayaDecoder;

impl HimalayaDisplayDecoder for CanonicalPlainHimalayaDecoder {
    fn sender_address(&mut self, sender: &str)
        -> Result<Option<String>, HimalayaDisplayDecodeError>
    {
        canonical_sender_address(sender)
    }

    fn visible_html(&mut self, _html: &str) -> Result<String, HimalayaDisplayDecodeError> {
        Err(HimalayaDisplayDecodeError)
    }
}


/// Concrete bounded decoder for the native Gmail read port. Sender recognition
/// and HTML lexical support are both subsets; unsupported input is unavailable.
#[derive(Default)]
pub struct CanonicalHimalayaDecoder;

impl HimalayaDisplayDecoder for CanonicalHimalayaDecoder {
    fn sender_address(&mut self, sender: &str)
        -> Result<Option<String>, HimalayaDisplayDecodeError>
    {
        canonical_sender_address(sender)
    }

    fn visible_html(&mut self, html: &str) -> Result<String, HimalayaDisplayDecodeError> {
        crate::search_html_lexer::decode_native_visible_html(html)
            .map_err(|_| HimalayaDisplayDecodeError)
    }
}
