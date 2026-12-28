//! Serialization adapter for the existing pure command envelope.
//! Both normalization and authority remain with the transaction owner.
use serde_json::{json, Value};

use crate::{
    command::keys,
    delivery_state::{
        reconcile_record, AuditEvent, Check, CheckMetadata, DraftState, DraftStatus, Lease, RowWrite,
        TransitionError,
    },
};

type InputResult<T> = Result<T, &'static str>;
const INVALID: &str = "invalid_request";

fn exact(value: &Value, fields: &[&str]) -> InputResult<()> {
    keys(value, fields).then_some(()).ok_or(INVALID)
}

fn text(value: &Value) -> InputResult<&str> {
    value.as_str().ok_or(INVALID)
}

fn number(value: &Value) -> InputResult<i64> {
    value.as_i64().ok_or(INVALID)
}

fn time(value: &Value) -> InputResult<f64> {
    value.as_f64().filter(|n| n.is_finite()).ok_or(INVALID)
}

fn boolean(value: &Value) -> InputResult<bool> {
    value.as_bool().ok_or(INVALID)
}

fn optional_text(value: &Value) -> InputResult<Option<&str>> {
    if value.is_null() {
        Ok(None)
    } else {
        Ok(Some(text(value)?))
    }
}

fn optional_number(value: &Value) -> InputResult<Option<i64>> {
    if value.is_null() {
        Ok(None)
    } else {
        Ok(Some(number(value)?))
    }
}

fn optional_time(value: &Value) -> InputResult<Option<f64>> {
    if value.is_null() {
        Ok(None)
    } else {
        Ok(Some(time(value)?))
    }
}

fn metadata(value: &Value) -> InputResult<CheckMetadata> {
    exact(
        value,
        &["attempts", "next_check_at", "last_checked_at", "reason", "evidence_json"],
    )?;
    Ok(CheckMetadata {
        attempts: number(&value["attempts"])?,
        next_check_at: optional_time(&value["next_check_at"])?,
        last_checked_at: optional_time(&value["last_checked_at"])?,
        reason: text(&value["reason"])?.to_owned(),
        evidence_json: text(&value["evidence_json"])?.to_owned(),
    })
}

fn row(value: &Value) -> InputResult<DraftState> {
    exact(value, &["status", "delivery_state", "generation", "receipt", "metadata"])?;
    Ok(DraftState {
        status: DraftStatus::from_stored(text(&value["status"])?),
        delivery_state: text(&value["delivery_state"])?.to_owned(),
        generation: number(&value["generation"])?,
        receipt: text(&value["receipt"])?.to_owned(),
        metadata: metadata(&value["metadata"])?,
    })
}

fn lease(value: &Value) -> InputResult<Option<Lease<'_>>> {
    if value.is_null() {
        return Ok(None);
    }
    exact(value, &["worker_id", "lease_until"])?;
    Ok(Some(Lease {
        worker_id: text(&value["worker_id"])?,
        lease_until: time(&value["lease_until"])?,
    }))
}

fn check(value: &Value) -> InputResult<Check<'_>> {
    exact(
        value,
        &[
            "now", "automatic", "terminal_unknown", "next_check_at", "previous_status",
            "previous_delivery_state", "expected_generation", "expected_lease_owner",
            "resolution", "receipt", "reason", "evidence_json",
        ],
    )?;
    Ok(Check {
        now: time(&value["now"])?,
        automatic: boolean(&value["automatic"])?,
        terminal_unknown: boolean(&value["terminal_unknown"])?,
        next_check_at: optional_time(&value["next_check_at"])?,
        previous_status: optional_text(&value["previous_status"])?,
        previous_delivery_state: optional_text(&value["previous_delivery_state"])?,
        expected_generation: optional_number(&value["expected_generation"])?,
        expected_lease_owner: optional_text(&value["expected_lease_owner"])?,
        resolution: optional_text(&value["resolution"])?,
        receipt: optional_text(&value["receipt"])?,
        reason: optional_text(&value["reason"])?,
        evidence_json: text(&value["evidence_json"])?,
    })
}

fn metadata_json(meta: &CheckMetadata) -> Value {
    json!({
        "attempts":meta.attempts,"next_check_at":meta.next_check_at,
        "last_checked_at":meta.last_checked_at,"reason":meta.reason,
        "evidence_json":meta.evidence_json
    })
}

fn row_json(row: &DraftState) -> Value {
    json!({
        "status":row.status.as_str(),"delivery_state":row.delivery_state,
        "generation":row.generation,"receipt":row.receipt,"metadata":metadata_json(&row.metadata)
    })
}

fn event_json(event: &AuditEvent) -> Value {
    json!({
        "checked_at":event.checked_at,"automatic":event.automatic,
        "previous_status":event.previous_status.as_str(),
        "previous_delivery_state":event.previous_delivery_state,
        "new_status":event.new_status.as_str(),"new_delivery_state":event.new_delivery_state,
        "resolution":event.resolution,"reason":event.reason,"evidence_json":event.evidence_json
    })
}

pub(crate) fn evaluate(input: &Value) -> InputResult<Value> {
    exact(input, &["row", "lease", "check"])?;
    let row = row(&input["row"])?;
    let lease = lease(&input["lease"])?;
    let check = check(&input["check"])?;
    let decision = reconcile_record(&row, lease, &check).map_err(|error| match error {
        TransitionError::AttemptsOverflow => "state_integer_overflow",
    })?;
    let write = match &decision.write {
        RowWrite::None => json!({"kind":"none"}),
        RowWrite::Metadata(meta) => json!({"kind":"metadata","metadata":metadata_json(meta)}),
        RowWrite::MarkDeliveryUnknown(meta) => {
            json!({"kind":"mark_delivery_unknown","metadata":metadata_json(meta)})
        }
    };
    Ok(json!({
        "row_write":write,
        "final_state":row_json(&decision.final_state),
        "event":event_json(&decision.event),
        "stale_reason":decision.stale.as_ref().map(|reason| reason.as_str())
    }))
}
