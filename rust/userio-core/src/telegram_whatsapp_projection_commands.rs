//! Local pure command DTOs for the existing ordinary SDK read callsites.
//! These are not provider requests or authority grants: the Python callers
//! supply already-observed display fields and the existing stable reference.

use crate::{telegram_sdk_read as telegram, whatsapp_read_adapter as whatsapp};
use serde_json::Value;

const INVALID: &str = "invalid_request";

fn exact(value: &Value, fields: &[&str]) -> Result<(), &'static str> {
    if value.as_object().is_some_and(|object| {
        object.len() == fields.len() && fields.iter().all(|field| object.contains_key(*field))
    }) {
        Ok(())
    } else {
        Err(INVALID)
    }
}

fn chat_id(value: &Value) -> Result<telegram::ChatId, &'static str> {
    if let Some(text) = value.as_str() {
        Ok(telegram::ChatId::Text(text.to_owned()))
    } else {
        value.as_i64().map(telegram::ChatId::Number).ok_or(INVALID)
    }
}

fn optional_text(value: &Value) -> Result<Option<String>, &'static str> {
    if value.is_null() {
        Ok(None)
    } else {
        value
            .as_str()
            .map(|text| Some(text.to_owned()))
            .ok_or(INVALID)
    }
}

fn flag(value: &Value) -> Result<bool, &'static str> {
    value.as_bool().ok_or(INVALID)
}

pub(crate) fn whatsapp_project_message(input: &Value) -> Result<Value, &'static str> {
    exact(input, &["item", "bridge_id", "stable_ref_id"])?;
    let bridge = input["bridge_id"].as_str().ok_or(INVALID)?;
    let stable = input["stable_ref_id"].as_u64().ok_or(INVALID)?;
    // The existing caller computed the stable SDK ID before entering this
    // display command. An unrelated raw key cannot acquire that reference.
    let resolve = |observed: &str| (observed == bridge).then_some(stable);
    whatsapp::project_message(&input["item"], &resolve)
        .map(|message| message.to_sdk_value())
        .map_err(|_| INVALID)
}

pub(crate) fn whatsapp_project_summary(input: &Value) -> Result<Value, &'static str> {
    exact(input, &["chat_id"])?;
    let id = input["chat_id"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or(INVALID)?;
    Ok(whatsapp::ChatSummary { id: id.to_owned() }.to_sdk_value())
}

pub(crate) fn whatsapp_project_summaries(input: &Value) -> Result<Value, &'static str> {
    exact(input, &["chat_ids"])?;
    let ids = input["chat_ids"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .map(|value| value.as_str().ok_or(INVALID))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Value::Array(
        whatsapp::project_chat_summaries(ids)
            .iter()
            .map(whatsapp::ChatSummary::to_sdk_value)
            .collect(),
    ))
}

pub(crate) fn telegram_project_dialog(input: &Value) -> Result<Value, &'static str> {
    exact(
        input,
        &[
            "id",
            "dialog_title",
            "entity_title",
            "first_name",
            "username",
            "broadcast",
            "megagroup",
            "group",
            "unread_count",
        ],
    )?;
    let facts = telegram::DialogFacts {
        id: chat_id(&input["id"])?,
        dialog_title: optional_text(&input["dialog_title"])?,
        entity_title: optional_text(&input["entity_title"])?,
        first_name: optional_text(&input["first_name"])?,
        username: optional_text(&input["username"])?,
        broadcast: flag(&input["broadcast"])?,
        megagroup: flag(&input["megagroup"])?,
        group: flag(&input["group"])?,
        unread_count: input["unread_count"].as_i64().ok_or(INVALID)?,
    };
    Ok(telegram::project_dialog(&facts))
}

pub(crate) fn telegram_project_message(input: &Value) -> Result<Value, &'static str> {
    exact(
        input,
        &[
            "chat_id",
            "id",
            "message",
            "text",
            "sender_id",
            "document_mime",
            "file_mime",
            "has_photo",
            "filename",
            "caption",
            "prepared_button_labels",
            "out",
            "reply_to_msg_id",
        ],
    )?;
    let sender_id = if input["sender_id"].is_null() {
        None
    } else {
        Some(chat_id(&input["sender_id"])?)
    };
    let reply_to_msg_id = if input["reply_to_msg_id"].is_null() {
        None
    } else {
        Some(input["reply_to_msg_id"].as_i64().ok_or(INVALID)?)
    };
    let prepared_button_labels = input["prepared_button_labels"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .map(|row| {
            row.as_array()
                .ok_or(INVALID)?
                .iter()
                .map(|label| label.as_str().map(str::to_owned).ok_or(INVALID))
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    let facts = telegram::MessageFacts {
        id: input["id"].as_i64().ok_or(INVALID)?,
        message: optional_text(&input["message"])?,
        text: optional_text(&input["text"])?,
        sender_id,
        // Existing Python datetime remains outside this serializer.
        prepared_date: Value::Null,
        document_mime: optional_text(&input["document_mime"])?,
        file_mime: optional_text(&input["file_mime"])?,
        has_photo: flag(&input["has_photo"])?,
        filename: optional_text(&input["filename"])?,
        caption: optional_text(&input["caption"])?,
        prepared_button_labels,
        out: flag(&input["out"])?,
        reply_to_msg_id,
    };
    Ok(telegram::project_message(
        &chat_id(&input["chat_id"])?,
        &facts,
        "",
    ))
}

/// Ordinary metadata only; bytes, provider references and the completed read stay with the caller.
pub(crate) fn telegram_project_media_metadata(input: &Value) -> Result<Value, &'static str> {
    exact(input, &["document_mime", "file_mime", "has_photo", "filename"])?;
    let document = optional_text(&input["document_mime"])?;
    let file = optional_text(&input["file_mime"])?;
    let filename = optional_text(&input["filename"])?;
    let mime = telegram::media_type(document.as_deref(), file.as_deref(), flag(&input["has_photo"])?);
    Ok(serde_json::json!({"mime_type":mime,"filename":filename}))
}

#[cfg(test)]
mod media_metadata_tests {
    use serde_json::json;
    use crate::command::execute_pure;

    #[test]
    fn media_metadata_preserves_mime_priority_empty_and_photo_default() {
        for (document,file,photo,filename,want) in [
            (Some("application/pdf"),Some("image/png"),false,Some("fixture.pdf"),Some("application/pdf")),
            (Some(""),Some("image/png"),false,Some(""),Some("image/png")),
            (None,Some(""),false,None,Some("")),
            (None,None,false,None,None),
            (None,Some(""),true,Some("фото.jpg"),Some("image/jpeg")),
        ] {
            let request = json!({"version":1,"request_id":"fixture","operation":"telegram.project_media_metadata",
                "input":{"document_mime":document,"file_mime":file,"has_photo":photo,"filename":filename}});
            let result = execute_pure(&request);
            assert_eq!(result, json!({"version":1,"request_id":"fixture","ok":true,
                "result":{"mime_type":want,"filename":filename}}));
        }
        let invalid = json!({"version":1,"request_id":"fixture","operation":"telegram.project_media_metadata",
            "input":{"document_mime":null,"file_mime":null,"has_photo":true,"filename":null,"bytes":"never passed"}});
        assert_eq!(execute_pure(&invalid)["ok"],false);
        let invalid_type = json!({"version":1,"request_id":"fixture","operation":"telegram.project_media_metadata",
            "input":{"document_mime":42,"file_mime":null,"has_photo":true,"filename":null}});
        assert_eq!(execute_pure(&invalid_type)["error"]["code"], "invalid_request");
    }
}
