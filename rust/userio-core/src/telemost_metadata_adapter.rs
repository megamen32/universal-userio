//! Read-only Telemost metadata adapter, unactivated migration source.
//! List and get retain the original already-admitted record payloads. The
//! caller still owns the owner/record identity, filesystem or other source
//! selection, ordinary capability checks and all effects. No recording,
//! media, transport, account, URL entry, UUID/path handling or mutation here.
#[path = "telemost_metadata_projection.rs"]
mod projection;

use serde_json::{json, Value};

/// The only supported effects are obtaining one already-admitted metadata
/// observation. These are descriptive read requirements; they grant no
/// authority, carry no credentials and cannot perform I/O.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MetadataRead {
    List,
    Single,
}

/// The caller supplies exactly the observation requested, after its existing
/// ownership and record-identity checks. A single record is never inferred
/// from a list, nor is an empty collection treated as a missing record.
#[derive(Debug)]
pub(crate) enum AdmittedMetadata<'a> {
    List(&'a [Value]),
    Single(&'a Value),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MetadataError {
    WrongObservationKind,
    InvalidRecord,
    InvalidStartedAt,
}

fn started_at(record: &Value) -> Result<f64, MetadataError> {
    if !record.is_object() {
        return Err(MetadataError::InvalidRecord);
    }
    timestamp(record.get("started_at").ok_or(MetadataError::InvalidStartedAt)?)
}

fn timestamp(value: &Value) -> Result<f64, MetadataError> {
    let n = value.as_number().ok_or(MetadataError::InvalidStartedAt)?;
    // The existing writer records wall-clock time.time(), ordinarily finite
    // and well within the exact integer range. Reject out-of-range integers
    // instead of silently rounding them to an equal floating-point key.
    const MAX_EXACT_INTEGER: u64 = (1u64 << 53) - 1;
    if n.as_i64().is_some_and(|v| v.unsigned_abs() > MAX_EXACT_INTEGER)
        || n.as_u64().is_some_and(|v| v > MAX_EXACT_INTEGER)
    {
        return Err(MetadataError::InvalidStartedAt);
    }
    n.as_f64()
        .filter(|time| time.is_finite())
        .ok_or(MetadataError::InvalidStartedAt)
}

/// Local pure command consumes only already-admitted ordering keys. Returned
/// indices address the caller's existing records; this never admits or loads one.
pub(crate) fn order_times_input(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["started_at"]) {
        return Err("invalid_request");
    }
    let times = input["started_at"].as_array().ok_or("invalid_request")?;
    let times = times.iter().map(timestamp).collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid_request")?;
    let indices = projection::newest_first(&times).ok_or("invalid_request")?;
    Ok(json!({"indices":indices}))
}

/// Preserve the original HTTP list/get envelope. Inspect only the list's
/// ordering key; every already-admitted record remains opaque and unchanged.
/// The single result cannot manufacture a record or select another record.
pub(crate) fn project(
    requirement: MetadataRead,
    observation: AdmittedMetadata<'_>,
) -> Result<Value, MetadataError> {
    match (requirement, observation) {
        (MetadataRead::List, AdmittedMetadata::List(records)) => {
            let times = records.iter().map(started_at).collect::<Result<Vec<_>, _>>()?;
            let indices = projection::newest_first(&times).ok_or(MetadataError::InvalidStartedAt)?;
            let records: Vec<_> = indices.into_iter().map(|index| &records[index]).collect();
            Ok(json!({"meetings":records}))
        }
        (MetadataRead::Single, AdmittedMetadata::Single(record)) => {
            if !record.is_object() {
                return Err(MetadataError::InvalidRecord);
            }
            Ok(json!({"meeting":record}))
        }
        _ => Err(MetadataError::WrongObservationKind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_list_orders_ties_and_preserves_original_metadata() {
        let rows = [
            json!({"id":"first","started_at":2,"status":"pending","note":"one"}),
            json!({"id":"old","started_at":1,"status":"unknown"}),
            json!({"id":"tie","started_at":2.0,"status":"finished"}),
        ];
        assert_eq!(
            project(MetadataRead::List, AdmittedMetadata::List(&rows)).unwrap(),
            json!({"meetings":[rows[0],rows[2],rows[1]]})
        );
    }

    #[test]
    fn list_caps_at_50_and_empty_is_explicit() {
        let rows: Vec<_> = (0..61).map(|i|json!({"id":i.to_string(),"started_at":i})).collect();
        let result=project(MetadataRead::List,AdmittedMetadata::List(&rows)).unwrap();
        let list=result["meetings"].as_array().unwrap();
        assert_eq!(list.len(), 50);
        assert_eq!(list.first().unwrap()["id"], "60");
        assert_eq!(list.last().unwrap()["id"], "11");
        assert_eq!(
            project(MetadataRead::List,AdmittedMetadata::List(&[])).unwrap(),
            json!({"meetings":[]})
        );
    }

    #[test]
    fn single_is_exact_original_object_and_cannot_use_list_or_scalar() {
        let record=json!({"id":"fixture","started_at":1,"status":"pending"});
        assert_eq!(
            project(MetadataRead::Single,AdmittedMetadata::Single(&record)).unwrap(),
            json!({"meeting":record})
        );
        assert_eq!(
            project(MetadataRead::Single,AdmittedMetadata::List(&[record])),
            Err(MetadataError::WrongObservationKind)
        );
        assert_eq!(
            project(MetadataRead::Single,AdmittedMetadata::Single(&Value::Null)),
            Err(MetadataError::InvalidRecord)
        );
    }

    #[test]
    fn malformed_list_cannot_hide_a_later_record() {
        for invalid in [json!({"id":"missing"}), json!({"started_at":"2"}),
                        json!({"started_at":9007199254740993u64}), json!({"started_at":null})] {
            assert_eq!(
                project(MetadataRead::List,AdmittedMetadata::List(&[json!({"started_at":1}),invalid])),
                Err(MetadataError::InvalidStartedAt)
            );
        }
    }
}
