//! Source-only DION first-page history normalization on already-decoded rows.
//! Authority, account/peer lookup, provider decoding and transport remain with
//! the existing connector. This module cannot open a client or authorize a read.
//! Ordinary strings, finite decoded timestamps and already-projected attachment
//! records are the typed boundary; no ciphertext, credentials or provider requests.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HistoryError { InvalidRequest, UnsupportedOperation, NotFound, Forbidden, Unknown }
impl HistoryError {
    pub(crate) fn code(self) -> &'static str { match self {
        Self::InvalidRequest=>"invalid_request", Self::UnsupportedOperation=>"unsupported_operation",
        Self::NotFound=>"not_found", Self::Forbidden=>"forbidden", Self::Unknown=>"unknown",
    }}
}

/// These identities are supplied by the existing authorized, account-bound
/// caller. A value of this type is not an authorization or permission receipt.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BoundHistory<'a> {
    pub(crate) account_ref: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) peer_id: &'a str,
    pub(crate) own_provider_user: &'a str,
}

/// Typed equivalent of the existing connector v1 history.refresh envelope.
/// JSON field/type/shape checks remain outside this ordinary decoded boundary.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HistoryRefresh<'a> {
    pub(crate) version: u32,
    pub(crate) request_id: &'a str,
    pub(crate) operation: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) cursor: &'a str,
    pub(crate) limit: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FirstPageEffect<'a> {
    pub(crate) peer_id: &'a str,
    pub(crate) after: &'static str,
    pub(crate) limit: u16,
}

/// The supplied port is already bound to the selected account. It has only a
/// first-page read, no client construction, send, ACK, retry, or mutation.
/// A malformed provider page/row is an error at the external decoder boundary.
pub(crate) trait DecodedHistoryPort<A> {
    type Error;
    fn first_page(&mut self, effect: FirstPageEffect<'_>) -> Result<Vec<DecodedDionRow<A>>, Self::Error>;
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RefreshError<E> { Projection(HistoryError), Transport(E) }

/// Body and attachments come from the existing decoded _body/_attachments
/// boundary, timestamps from _time and its raw updated/created equality rule.
/// Missing ordinary scalar strings are represented by empty strings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DecodedDionRow<A> {
    pub(crate) provider_message_id: String,
    pub(crate) peer_id: String,
    pub(crate) created_at: f64,
    pub(crate) edited_at: f64,
    pub(crate) creator_id: String,
    pub(crate) nested_creator_id: String,
    pub(crate) creator_name: String,
    pub(crate) creator_email: String,
    pub(crate) decoded_body: String,
    pub(crate) decoded_attachments: Vec<A>,
    pub(crate) provider_reply_to: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Direction { Incoming, Outgoing }

/// Exact intermediate arguments used by legacy Messenger._project, plus
/// provider ID for stable sorting. Canonical source/author and stored media
/// fallback still belong to that existing projection, not this adapter.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HistoryMessage<A> {
    pub(crate) message_id: String,
    pub(crate) provider_message_id: String,
    pub(crate) direction: Direction,
    pub(crate) sender: String,
    pub(crate) sender_name: String,
    pub(crate) body: String,
    pub(crate) received_at: f64,
    pub(crate) edited_at: f64,
    pub(crate) attachments: Vec<A>,
    pub(crate) provider_reply_to: String,
}
impl<A> HistoryMessage<A> {
    pub(crate) fn requires_existing_attachment_lookup(&self) -> bool { self.attachments.is_empty() }
}

/// Connector page metadata matches the existing history.refresh result.
/// `messages` are intentionally intermediate projection inputs, not public
/// MCP messages or evidence that the final route/authority was activated.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HistoryPage<A> {
    pub(crate) request_id: String,
    pub(crate) messages: Vec<HistoryMessage<A>>,
    pub(crate) next_cursor: &'static str,
    pub(crate) partial: bool,
    pub(crate) more_stored: bool,
    pub(crate) page_limit: u16,
}

fn plan<'a>(bound: &BoundHistory<'a>, req: &HistoryRefresh<'_>) -> Result<FirstPageEffect<'a>,HistoryError> {
    if req.version!=1 || req.request_id.is_empty() || req.operation!="history.refresh" || req.account_ref!=bound.account_ref || !(1..=100).contains(&req.limit) {
        return Err(HistoryError::InvalidRequest);
    }
    if !req.cursor.is_empty(){ return Err(HistoryError::UnsupportedOperation); }
    if bound.conversation_id!=req.conversation_id || bound.peer_id.is_empty(){ return Err(HistoryError::NotFound); }
    if bound.own_provider_user.is_empty(){ return Err(HistoryError::Forbidden); }
    Ok(FirstPageEffect{peer_id:bound.peer_id,after:"",limit:req.limit})
}

fn first_nonempty<'a>(values: &[&'a str]) -> &'a str {
    values.iter().copied().find(|value| !value.is_empty()).unwrap_or("")
}
fn prefix(value: &str, max: usize) -> String { value.chars().take(max).collect() }
fn valid_provider_id(value: &str) -> bool {
    !value.is_empty() && value.len()<=160 && value.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch,b'_'|b'-'))
}

fn normalize_row<A>(bound: &BoundHistory<'_>, row: DecodedDionRow<A>) -> Result<HistoryMessage<A>,HistoryError> {
    if row.peer_id!=bound.peer_id || !valid_provider_id(&row.provider_message_id) || row.created_at==0.0 || !row.created_at.is_finite() || !row.edited_at.is_finite() || row.decoded_body.is_empty() {
        return Err(HistoryError::Unknown);
    }
    let creator=first_nonempty(&[&row.creator_id,&row.nested_creator_id]);
    let sender_name=prefix(first_nonempty(&[&row.creator_name,&row.creator_email,creator]),160);
    let direction=if !creator.is_empty() && creator==bound.own_provider_user {Direction::Outgoing}else{Direction::Incoming};
    Ok(HistoryMessage{
        message_id:format!("{}|{}:{}",bound.account_ref,bound.peer_id,row.provider_message_id),
        provider_message_id:row.provider_message_id,
        direction,sender:first_nonempty(&[creator,&row.peer_id]).to_owned(),sender_name,
        body:prefix(&row.decoded_body,50_000),received_at:row.created_at,edited_at:row.edited_at,
        attachments:row.decoded_attachments,provider_reply_to:row.provider_reply_to,
    })
}

pub(crate) fn normalize_page<A>(bound: &BoundHistory<'_>, req: &HistoryRefresh<'_>, rows: Vec<DecodedDionRow<A>>) -> Result<HistoryPage<A>,HistoryError> {
    let effect=plan(bound,req)?;
    if rows.len()>usize::from(effect.limit){ return Err(HistoryError::Unknown); }
    // Collect before publishing: one malformed row rejects the entire page.
    let mut messages=rows.into_iter().map(|row|normalize_row(bound,row)).collect::<Result<Vec<_>,_>>()?;
    // Finite timestamps were checked. Stable sorting preserves ties exactly.
    messages.sort_by(|a,b|a.received_at.partial_cmp(&b.received_at).expect("finite timestamp")
        .then_with(||a.provider_message_id.cmp(&b.provider_message_id)));
    Ok(HistoryPage{request_id:req.request_id.to_owned(),messages,next_cursor:"",partial:true,more_stored:false,page_limit:req.limit})
}

pub(crate) fn refresh_once<A,P: DecodedHistoryPort<A>>(bound: &BoundHistory<'_>, req: &HistoryRefresh<'_>, port: &mut P) -> Result<HistoryPage<A>,RefreshError<P::Error>> {
    let effect=plan(bound,req).map_err(RefreshError::Projection)?;
    let rows=port.first_page(effect).map_err(RefreshError::Transport)?;
    normalize_page(bound,req,rows).map_err(RefreshError::Projection)
}


/// Decoded display text only. The caller retains provider decoding, identity,
/// row admission, attachments and effects. Python str.strip includes four
/// additional ASCII separators; preserve that exact presentation behavior.
pub(crate) fn project_body(input: &serde_json::Value) -> Result<serde_json::Value, &'static str> {
    let object = input.as_object().ok_or("invalid_request")?;
    if object.len() != 3 || !["plain", "formatted_parts", "has_attachments"]
        .iter().all(|key| object.contains_key(*key)) {
        return Err("invalid_request");
    }
    let plain = input["plain"].as_str().ok_or("invalid_request")?;
    let parts = input["formatted_parts"].as_array().ok_or("invalid_request")?;
    let has_attachments = input["has_attachments"].as_bool().ok_or("invalid_request")?;
    let parts = parts.iter().map(|part| part.as_str().ok_or("invalid_request"))
        .collect::<Result<Vec<_>, _>>()?;
    let strip = |c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}');
    let plain = plain.trim_matches(strip);
    if !plain.is_empty() {
        return Ok(serde_json::json!(plain));
    }
    let formatted = parts.concat();
    let formatted = formatted.trim_matches(strip);
    Ok(serde_json::json!(if !formatted.is_empty() {
        formatted
    } else if has_attachments {
        "[Вложение DION]"
    } else {
        ""
    }))
}

#[cfg(test)]
mod body_projection_tests {
    use super::project_body;
    use serde_json::json;

    #[test]
    fn preserves_plain_priority_and_python_whitespace() {
        assert_eq!(project_body(&json!({"plain":"\u{001c} hello \u{001f}",
            "formatted_parts":["ignored"], "has_attachments":true})), Ok(json!("hello")));
        assert_eq!(project_body(&json!({"plain":"\u{0085}",
            "formatted_parts":[" first", " second \u{001d}"], "has_attachments":true})),
            Ok(json!("first second")));
    }

    #[test]
    fn preserves_attachment_placeholder_and_empty_body() {
        for (has_attachments, expected) in [(true, "[Вложение DION]"), (false, "")] {
            assert_eq!(project_body(&json!({"plain":" ", "formatted_parts":[" ", "\u{001e}"],
                "has_attachments":has_attachments})), Ok(json!(expected)));
        }
        assert_eq!(project_body(&json!({"plain":"", "formatted_parts":[3],
            "has_attachments":false})), Err("invalid_request"));
    }
}
