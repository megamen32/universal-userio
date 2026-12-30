//! Typed companion for prepared, already-authorized message pairs.
use super::{invalid_request, plain_string};
use pyo3::{
    prelude::*,
    types::{PyBool, PyDict, PyList, PyTuple},
};
use userio_core::source_projection::{author_view, source_view, Author, Routing, Source};

fn tuple_fields<'py>(v: &Bound<'py, PyAny>, length: usize) -> PyResult<Vec<Bound<'py, PyAny>>> {
    let v = v.cast_exact::<PyTuple>().map_err(|_| invalid_request())?;
    if v.len() != length {
        return Err(invalid_request());
    }
    Ok(v.iter().collect())
}
fn text<'a>(v: &'a [Bound<'_, PyAny>], i: usize) -> PyResult<&'a str> {
    plain_string(v.get(i)).ok_or_else(invalid_request)
}
fn flag(v: &[Bound<'_, PyAny>], i: usize) -> PyResult<bool> {
    Ok(v[i]
        .cast_exact::<PyBool>()
        .map_err(|_| invalid_request())?
        .is_true())
}
fn route<'a>(v: &'a [Bound<'_, PyAny>]) -> PyResult<Routing<'a>> {
    Ok(Routing {
        author_id: text(v, 0)?,
        author_name: text(v, 1)?,
        author_username: text(v, 2)?,
        author_first_name: text(v, 3)?,
        author_last_name: text(v, 4)?,
        reply_to_message_id: text(v, 5)?,
        reply_to_msg_id: text(v, 6)?,
        reply_to_top_id: text(v, 7)?,
        thread_id: text(v, 8)?,
        forum_topic: flag(v, 9)?,
        is_exact_account_mention: flag(v, 10)?,
        is_reply_to_account: flag(v, 11)?,
    })
}

#[pyfunction]
pub(super) fn evaluate_message_pairs<'py>(
    py: Python<'py>,
    request_id: &Bound<'py, PyAny>,
    rows: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    let id = plain_string(Some(request_id)).ok_or_else(invalid_request)?;
    if id.is_empty() || id.chars().count() > 512 {
        return Err(invalid_request());
    }
    let rows = rows.cast_exact::<PyList>().map_err(|_| invalid_request())?;
    if rows.is_empty() || rows.len() > super::MAX_BATCH / 2 {
        return Err(invalid_request());
    }
    let results = PyList::empty(py);
    for row in rows.iter() {
        let p = tuple_fields(&row, 4)?;
        let a = tuple_fields(&p[0], 8)?;
        let s = tuple_fields(&p[1], 10)?;
        let ar = tuple_fields(&p[2], 12)?;
        let sr = tuple_fields(&p[3], 12)?;
        let author = Author {
            channel: text(&a, 0)?,
            account_ref: text(&a, 1)?,
            conversation_kind: text(&a, 2)?,
            peer_id: text(&a, 3)?,
            direction: text(&a, 4)?,
            sender: text(&a, 5)?,
            sender_name: text(&a, 6)?,
            gmail_sender_id: text(&a, 7)?,
        };
        let source = Source {
            account_ref: text(&s, 0)?,
            conversation_id: text(&s, 1)?,
            peer_id: text(&s, 2)?,
            conversation_kind: text(&s, 3)?,
            channel: text(&s, 4)?,
            message_id: text(&s, 5)?,
            provider_message_id: text(&s, 6)?,
            direction: text(&s, 7)?,
            thread_id: text(&s, 8)?,
            reply_to: text(&s, 9)?,
        };
        if (
            author.channel,
            author.account_ref,
            author.conversation_kind,
            author.peer_id,
            author.direction,
        ) != (
            source.channel,
            source.account_ref,
            source.conversation_kind,
            source.peer_id,
            source.direction,
        ) {
            return Err(invalid_request());
        }
        let a = author_view(author, route(&ar)?);
        let s = source_view(source, route(&sr)?);
        let author = PyDict::new(py);
        for (k, v) in [
            ("id", a.id),
            ("name", a.name),
            ("username", a.username),
            ("first_name", a.first_name),
            ("last_name", a.last_name),
            ("role", a.role),
        ] {
            author.set_item(k, v)?;
        }
        let source = PyDict::new(py);
        for (k, v) in [
            ("account_ref", s.source.account_ref),
            ("conversation_id", s.source.conversation_id),
            ("peer_id", s.source.peer_id),
            ("conversation_kind", s.source.conversation_kind),
            ("channel", s.source.channel),
            ("message_id", s.source.message_id),
            ("provider_message_id", s.source.provider_message_id),
            ("direction", s.source.direction),
            ("thread_id", s.thread_id),
            (
                "reply_to_provider_message_id",
                s.reply_to_provider_message_id,
            ),
        ] {
            source.set_item(k, v)?;
        }
        let invocation = PyDict::new(py);
        invocation.set_item("mention", s.mention)?;
        invocation.set_item("reply", s.reply)?;
        source.set_item("invocation", invocation)?;
        let pair = PyList::empty(py);
        pair.append(author)?;
        pair.append(source)?;
        results.append(pair)?;
    }
    let out = PyDict::new(py);
    out.set_item("version", 1)?;
    out.set_item("request_id", id)?;
    out.set_item("ok", true)?;
    out.set_item("result", results)?;
    Ok(out)
}
