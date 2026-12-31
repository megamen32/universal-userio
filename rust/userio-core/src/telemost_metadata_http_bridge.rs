//! Adapter-facing glue for the existing Telemost metadata GET envelopes.
//! This operates only on a response already admitted and loaded by the
//! original HTTP adapter. It does not interpret a path, choose an owner,
//! obtain a record, expose media, or create a route/capability.
use crate::telemost_metadata_adapter::{
    project, AdmittedMetadata, MetadataError, MetadataRead,
};
use serde_json::Value;

/// Decode the exact existing one-arm HTTP metadata DTO, match it to the
/// caller's requested read kind and apply the native metadata projection.
/// The caller still owns the original owner/record binding. The opaque
/// record payload is never traversed except for the list's ordering key.
pub(crate) fn project_admitted_http_body(
    expected: MetadataRead,
    body: &Value,
) -> Result<Value, MetadataError> {
    let object = body.as_object().ok_or(MetadataError::WrongObservationKind)?;
    if object.len() != 1 {
        return Err(MetadataError::WrongObservationKind);
    }
    let observation = match expected {
        MetadataRead::List => {
            let records = object.get("meetings")
                .ok_or(MetadataError::WrongObservationKind)?
                .as_array()
                .ok_or(MetadataError::InvalidRecord)?;
            AdmittedMetadata::List(records)
        }
        MetadataRead::Single => {
            let record = object.get("meeting").ok_or(MetadataError::WrongObservationKind)?;
            AdmittedMetadata::Single(record)
        }
    };
    project(expected, observation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn existing_http_list_and_get_envelope_shapes() {
        let old=json!({"id":"old","started_at":1,"status":"pending"});
        let new=json!({"id":"new","started_at":2,"status":"finished"});
        let list=json!({"meetings":[old,new]});
        assert_eq!(
            project_admitted_http_body(MetadataRead::List,&list).unwrap(),
            json!({"meetings":[new,old]})
        );
        let single=json!({"meeting":{"id":"fixture","started_at":1,"status":"unknown"}});
        assert_eq!(project_admitted_http_body(MetadataRead::Single,&single).unwrap(),single);
        let empty=json!({"meetings":[]});
        assert_eq!(project_admitted_http_body(MetadataRead::List,&empty).unwrap(),empty);
    }

    #[test]
    fn never_convert_other_arm_or_mixed_response_into_success() {
        for body in [json!({"meetings":[]}),json!({"meeting":{},"meetings":[]}),json!({"error":"not found"})] {
            assert_eq!(
                project_admitted_http_body(MetadataRead::Single,&body),
                Err(MetadataError::WrongObservationKind)
            );
        }
        assert_eq!(
            project_admitted_http_body(MetadataRead::List,&json!({"meetings":null})),
            Err(MetadataError::InvalidRecord)
        );
        assert_eq!(
            project_admitted_http_body(MetadataRead::Single,&json!({"meeting":null})),
            Err(MetadataError::InvalidRecord)
        );
    }
}
