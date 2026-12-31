//! Thin fixed response-body reader for the exact registered Telegram gateway
//! capability GET and history_page POST. Consumes an already delivered body
//! through Read only; no request, networking, registry/client authority or
//! token. The future proven route producer owns the response status and body.
use super::{
    decode_capabilities, observe_history_response, HistoryResponse, Target, MAX_RESPONSE_BYTES,
};
use std::io::Read;

#[derive(Clone, Copy)]
pub(crate) enum FixedOperation<'a> {
    Capabilities,
    HistoryPage {
        expected_request_id: &'a str,
        target: &'a Target<'a>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResponseObservation {
    Refusal {
        code: &'static str,
        effect: &'static str,
    },
    Capabilities {
        history_page: bool,
    },
    History(HistoryResponse),
}

fn refusal(operation: FixedOperation<'_>, status: Option<u16>) -> ResponseObservation {
    let code = match operation {
        FixedOperation::Capabilities if matches!(status, Some(401 | 403)) => "forbidden",
        FixedOperation::Capabilities => "unavailable",
        FixedOperation::HistoryPage { .. } => "unknown",
    };
    ResponseObservation::Refusal {
        code,
        effect: "unknown",
    }
}

/// No response was obtained. It is not safe to infer a refusal or retry
/// permission from an unknown execute outcome.
pub(crate) fn consume_transport_failure(operation: FixedOperation<'_>) -> ResponseObservation {
    refusal(operation, None)
}

/// Legacy _request performs no redirects, and non-success HTTP statuses are
/// errors before the body is read. GET 401/403 is forbidden, all other GET
/// status/read/JSON failures unavailable, execute POST failures unknown. Even
/// oversized POST is unknown: legacy ConnectorError inherits ValueError and
/// is caught by _request's exception mapping. Preserve that distinction.
pub(crate) fn consume_response(
    operation: FixedOperation<'_>,
    status: u16,
    body: impl Read,
) -> ResponseObservation {
    if !(200..300).contains(&status) {
        return refusal(operation, Some(status));
    }
    let mut raw = Vec::new();
    if body
        .take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .is_err()
        || raw.len() > MAX_RESPONSE_BYTES
    {
        return refusal(operation, None);
    }
    // Raw bounded bytes remain private to the exact decoder, never returned
    // or formatted. In particular no accepted history result is a receipt.
    match operation {
        FixedOperation::Capabilities => match decode_capabilities(&raw) {
            Ok(observed) => ResponseObservation::Capabilities {
                history_page: observed.advertises_history_page(),
            },
            Err(()) => refusal(operation, None),
        },
        FixedOperation::HistoryPage {
            expected_request_id,
            target,
        } => ResponseObservation::History(observe_history_response(
            &raw,
            expected_request_id,
            target,
        )),
    }
}

#[cfg(test)]
#[path = "telegram_registry_response_reader_tests.rs"]
mod tests;
