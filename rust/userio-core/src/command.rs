//! One local versioned command envelope for shared pure domain operations.
//! No connector calls, listeners, credentials, or write authority.
use serde_json::{json, Value};

use crate::{archive_wav, attachment_presentation, context_budget, draft_formatting, delivery_command, delivery_presentation, peer_identity, question_acquire, read_contract, search_distance, source_projection_command};

fn error(id: &Value, code: &str) -> Value {
    json!({"version":1,"request_id":id,"ok":false,"error":{"code":code}})
}

pub(crate) fn keys(value: &Value, expected: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == expected.len() && expected.iter().all(|key| object.contains_key(*key))
    })
}

/// Typed v1 input, correlated result. The enclosing trusted runtime remains
/// responsible for policy and actual command/effect dispatch.
pub fn execute_pure(request: &Value) -> Value {
    let id = &request["request_id"];
    if !keys(request, &["version", "request_id", "operation", "input"])
        || request["version"].as_u64() != Some(1)
        || id.as_str().is_none_or(|s| s.is_empty() || s.chars().count() > 512)
    {
        return error(id, "invalid_request");
    }
    let input = &request["input"];
    let result = match request["operation"].as_str() {
        Some("connector.normalize_capabilities") => match crate::connector_capabilities::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("connector.validate_person_profile") => match crate::connector_person_profile::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("contact.telegram_projection") => match crate::contact_projection::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("matrix.accept_gap_page") => match crate::matrix_yandex_adapter_commands::evaluate_gap_page(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("matrix.project_room") => match crate::matrix_yandex_adapter_commands::matrix_project_room(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("yandex.project_chat") => match crate::matrix_yandex_adapter_commands::yandex_project_chat(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("whatsapp.project_message") => match crate::telegram_whatsapp_projection_commands::whatsapp_project_message(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("whatsapp.project_summary") => match crate::telegram_whatsapp_projection_commands::whatsapp_project_summary(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("whatsapp.project_summaries") => match crate::telegram_whatsapp_projection_commands::whatsapp_project_summaries(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("telegram.plan_worker_dial") => match crate::telegram_worker_lifecycle::dial(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("telegram.worker_lifecycle") => match crate::telegram_worker_lifecycle::lifecycle(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("telegram.validate_call_peer") => match crate::telegram_terminal_missed::validate_peer(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("telegram.validate_discard_receipt") => match crate::telegram_terminal_missed::validate_discard(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("telegram.validate_terminal_missed") => match crate::telegram_terminal_missed::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("telegram.project_dialog") => match crate::telegram_whatsapp_projection_commands::telegram_project_dialog(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("telegram.project_message") => match crate::telegram_whatsapp_projection_commands::telegram_project_message(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("telegram.project_media_metadata") => match crate::telegram_whatsapp_projection_commands::telegram_project_media_metadata(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("adapter.email.read_message") => match crate::mail_read_sdk_bridge::project_email_read_message(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("adapter.email.list_chats") => match crate::mail_read_sdk_bridge::project_email_chat_summaries(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("adapter.sms.decode_inbound") => match crate::sms_gateway_inbound::decode_inbound(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("adapter.sms.project_message") => match crate::sms_message_projection::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("adapter.sms.list_chats") => match crate::adapter_read_sdk::project_sms_chat_summaries(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("max.project_catalog_titles") => match crate::max_catalog_projection::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("max.plan_group_sender_lookup") => match crate::max_catalog_projection::group_sender_lookup(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("max.project_attachment_display") => match crate::max_catalog_projection::attachment_display(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("vk.project_message_text") => match crate::vk_message_text::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("question.phone_dialogue") => match crate::question_phone_dialogue::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("matrix.call_lifecycle") => match crate::matrix_call_lifecycle::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("matrix.verify_answer_receipt") => {
            if !keys(input, &["receipt", "engine_call_id"]) {
                return error(id, "invalid_request");
            }
            let Some(engine_call_id) = input["engine_call_id"].as_str() else {
                return error(id, "invalid_request");
            };
            let receipt = &input["receipt"];
            let facts = crate::matrix_inbound_intake::AnswerReceiptFacts {
                kind: receipt["type"].as_str(),
                state: receipt["state"].as_str(),
                call_id: receipt["callId"].as_str(),
                turns: receipt["turns"].as_u64(),
                text: receipt["text"].as_str(),
                cleanup: receipt["cleanup_acknowledged"].as_bool(),
                speech: receipt["local_speech_acknowledged"].as_bool(),
            };
            json!({"verified":crate::matrix_inbound_intake::verify_answer_receipt(facts, engine_call_id)})
        }
        Some("matrix.plan_inbound_checkpoint") => {
            if !keys(input, &["all_processed", "stopping"]) {
                return error(id, "invalid_request");
            }
            let (Some(all_processed), Some(stopping)) = (
                input["all_processed"].as_bool(), input["stopping"].as_bool()
            ) else {
                return error(id, "invalid_request");
            };
            json!({"advance":crate::matrix_inbound_intake::advance_checkpoint(all_processed, stopping)})
        }
        Some("matrix.plan_inbound_intake") => {
            if !keys(input, &["eligibility", "receipt_present", "stopping"]) {
                return error(id, "invalid_request");
            }
            let (Some(eligibility), Some(receipt_present), Some(stopping)) = (
                input["eligibility"].as_str(),
                input["receipt_present"].as_bool(),
                input["stopping"].as_bool(),
            ) else {
                return error(id, "invalid_request");
            };
            let Some(action) = crate::matrix_inbound_intake::plan(eligibility, receipt_present, stopping) else {
                return error(id, "invalid_request");
            };
            json!({"action":action})
        }
        Some("telemost.plan_stop_receipt") => {
            if !keys(input, &["acknowledged", "marker", "status"]) {
                return error(id, "invalid_request");
            }
            let (Some(acknowledged), Some(marker), Some(status)) = (
                input["acknowledged"].as_bool(),
                input["marker"].as_str(),
                input["status"].as_str(),
            ) else {
                return error(id, "invalid_request");
            };
            let Some(decision) = crate::telemost_stop_receipt::decide(acknowledged, marker, status) else {
                return error(id, "invalid_request");
            };
            json!({"decision":decision})
        }
        Some("telemost.plan_watch_tracks") => {
            use crate::telemost_watch_tracks::{prior_indices, TrackKey};
            if !keys(input, &["previous", "current"]) {
                return error(id, "invalid_request");
            }
            let decode = |rows: &Value| -> Option<Vec<TrackKey>> {
                let rows = rows.as_array()?;
                if rows.len() > 8 {
                    return None;
                }
                rows.iter().map(|row| {
                    if !keys(row, &["index", "filename"]) {
                        return None;
                    }
                    Some(TrackKey {
                        index: row["index"].as_u64()?,
                        filename: row["filename"].as_str()?.to_owned(),
                    })
                }).collect()
            };
            let (Some(previous), Some(current)) = (
                decode(&input["previous"]), decode(&input["current"])
            ) else {
                return error(id, "invalid_request");
            };
            let Some(indices) = prior_indices(&previous, &current) else {
                return error(id, "invalid_request");
            };
            json!({"previous_indices":indices})
        }
        Some("telemost.plan_archive_resume") => {
            if !keys(input, &["pending_offset", "total_frames"]) {
                return error(id, "invalid_request");
            }
            let (Some(cursor), Some(frames)) = (
                input["pending_offset"].as_u64(),
                input["total_frames"].as_u64(),
            ) else {
                return error(id, "invalid_request");
            };
            let Some(frame) = crate::telemost_archive_resume::start_frame(cursor, frames) else {
                return error(id, "invalid_request");
            };
            json!({"start_frame":frame})
        }
        Some("telemost.order_metadata_times") => match crate::telemost_metadata_adapter::order_times_input(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("dion.project_body") => match crate::dion_history_adapter::project_body(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("chatgpt.project_body") => match crate::chatgpt_body_projection::project_body(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("read.normalize_error") => {
            if !keys(input, &["code", "effect"]) {
                return error(id, "invalid_request");
            }
            let (code, effect) = read_contract::normalize_read_error(&input["code"], &input["effect"]);
            json!({"code":code,"effect":effect})
        }
        Some("read.project_stored_chat_fields") => match read_contract::project_stored_chat_fields(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("read.project_chat_summary") => {
            if !keys(input, &["id", "channel", "title", "preview", "unread"]) {
                return error(id, "invalid_request");
            }
            match read_contract::project_chat_summary(input) {
                Some(summary) => json!({"valid":true,"summary":summary}),
                None => json!({"valid":false}),
            }
        }
        Some("read.validate_one") => {
            if !keys(input, &["target", "result"]) || !input["target"].is_object() {
                return error(id, "invalid_request");
            }
            json!({"valid":read_contract::read_one(&input["target"], &input["result"])})
        }
        Some("history.validate_refresh_identities") => {
            if !keys(input, &["identities"]) {
                return error(id, "invalid_request");
            }
            json!({"valid":read_contract::unique_live_history_ids(&input["identities"])})
        }
        Some("history.validate_refresh_header_shape") => match crate::live_history_header::evaluate_provider_shape(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("telegram_event.parse_timestamp") => match crate::telegram_event_date::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("history.validate_refresh_item_shape") => match crate::live_history_identity_plan::row_shape::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("history.project_poll_observation") => match crate::poll_observation::project_fresh(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("history.validate_stored") => {
            if !keys(input, &["account_ref", "target", "result"]) || !input["target"].is_object() {
                return error(id, "invalid_request");
            }
            let Some(account) = input["account_ref"].as_str() else {
                return error(id, "invalid_request");
            };
            json!({"valid":read_contract::stored_history(account, &input["target"], &input["result"])})
        }
        Some("collect.select_result_page") => match read_contract::collect_result_page(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("peer.conversation_key") => {
            if !keys(
                input,
                &["source","account_ref","peer_id","sender","sender_folded",
                  "telegram_numeric_peer","native_sms"],
            ) {
                return error(id, "invalid_request");
            }
            let (Some(source),Some(account_ref),Some(peer_id),Some(sender),Some(sender_folded),
                Some(telegram_numeric_peer),Some(native_sms)) =
                (input["source"].as_str(),input["account_ref"].as_str(),
                 input["peer_id"].as_str(),input["sender"].as_str(),
                 input["sender_folded"].as_str(),input["telegram_numeric_peer"].as_bool(),
                 input["native_sms"].as_bool())
            else {
                return error(id, "invalid_request");
            };
            let key = peer_identity::conversation_key(peer_identity::PeerLexemes {
                source,account_ref,peer_id,sender,sender_folded,telegram_numeric_peer,native_sms,
            });
            json!({"conversation_key":key})
        }
        Some("message.project_author") => match source_projection_command::author(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("message.project_source") => match source_projection_command::source(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("delivery.present_receipt") => {
            if !keys(input, &["receipt"]) {
                return error(id, "invalid_request");
            }
            let Some(receipt) = input["receipt"].as_str() else {
                return error(id, "invalid_request");
            };
            delivery_presentation::fields(receipt)
        }
        Some("draft.normalize_spans") => {
            if !keys(input, &["text", "entities"]) {
                return error(id, "invalid_request");
            }
            let Some(text) = input["text"].as_str() else {
                return error(id, "invalid_request");
            };
            json!({"spans":draft_formatting::normalize(text, &input["entities"])})
        }
        Some("search.edit_distance") => {
            if !keys(input, &["a", "b", "maximum"]) {
                return error(id, "invalid_request");
            }
            let (Some(a), Some(b), Some(maximum)) =
                (input["a"].as_str(), input["b"].as_str(), input["maximum"].as_u64())
            else {
                return error(id, "invalid_request");
            };
            let maximum = usize::try_from(maximum).unwrap_or(usize::MAX);
            json!({"distance":search_distance::distance(a, b, maximum)})
        }
        Some("search.fts_terms") => {
            if !keys(input, &["tokens"]) {
                return error(id, "invalid_request");
            }
            let Some(tokens): Option<Vec<&str>> = input["tokens"].as_array()
                .and_then(|values| values.iter().map(Value::as_str).collect())
            else { return error(id, "invalid_request"); };
            let (exact, fuzzy) = search_distance::fts_terms(&tokens);
            json!({"exact":exact,"fuzzy":fuzzy})
        }
        Some("search.fuzzy_score") => {
            if !keys(input, &["tokens", "exact", "words"]) {
                return error(id, "invalid_request");
            }
            let Some(tokens): Option<Vec<&str>> = input["tokens"].as_array()
                .and_then(|values| values.iter().map(Value::as_str).collect())
            else { return error(id, "invalid_request"); };
            let Some(exact): Option<Vec<bool>> = input["exact"].as_array()
                .and_then(|values| values.iter().map(Value::as_bool).collect())
            else { return error(id, "invalid_request"); };
            let Some(words): Option<Vec<&str>> = input["words"].as_array()
                .and_then(|values| values.iter().map(Value::as_str).collect())
            else { return error(id, "invalid_request"); };
            if tokens.len() != exact.len() {
                return error(id, "invalid_request");
            }
            json!({"score":search_distance::fuzzy_score(&tokens, &exact, &words)})
        }
        Some("semantic.chunk_text") => {
            if !keys(input, &["text", "size"]) {
                return error(id, "invalid_request");
            }
            let (Some(text), Some(size)) =
                (input["text"].as_str(), input["size"].as_u64().and_then(|v| usize::try_from(v).ok()))
            else { return error(id, "invalid_request"); };
            let Some(chunks) = crate::semantic_chunk::partition(text, size) else {
                return error(id, "invalid_request");
            };
            json!({"chunks":chunks})
        }
        Some("context.select_suffix") => {
            if !keys(input, &["metadata", "token_limit"]) {
                return error(id, "invalid_request");
            }
            let Some(metadata): Option<Vec<&str>> = input["metadata"].as_array()
                .and_then(|values| values.iter().map(Value::as_str).collect())
            else { return error(id, "invalid_request"); };
            let Some(limit) = input["token_limit"].as_u64()
                .and_then(|value| usize::try_from(value).ok())
            else { return error(id, "invalid_request"); };
            let (start, available) = context_budget::select_suffix(&metadata, limit);
            json!({"start":start,"available":available})
        }
        Some("context.allocate_tokens") => {
            if !keys(input, &["needs", "available"]) {
                return error(id, "invalid_request");
            }
            let (Some(needs), Some(available)) =
                (input["needs"].as_array(), input["available"].as_u64())
            else {
                return error(id, "invalid_request");
            };
            let Some(needs): Option<Vec<usize>> = needs.iter()
                .map(|value| usize::try_from(value.as_u64()?).ok()).collect()
            else {
                return error(id, "invalid_request");
            };
            let Ok(available) = usize::try_from(available) else {
                return error(id, "invalid_request");
            };
            json!({"allocations":context_budget::allocate_tokens(&needs, available)})
        }
        Some("context.estimate_tokens") => {
            if !keys(input, &["text"]) {
                return error(id, "invalid_request");
            }
            let Some(text) = input["text"].as_str() else {
                return error(id, "invalid_request");
            };
            json!({"tokens":context_budget::estimated_tokens(text)})
        }
        Some("context.prefix_tokens") => {
            if !keys(input, &["text", "limit"]) {
                return error(id, "invalid_request");
            }
            let (Some(text), Some(limit)) = (input["text"].as_str(), input["limit"].as_u64()) else {
                return error(id, "invalid_request");
            };
            let limit = usize::try_from(limit).unwrap_or(usize::MAX);
            json!({"prefix":context_budget::prefix_for_tokens(text, limit)})
        }
        Some("archive.timeline_rows") => match crate::archive_timeline::evaluate(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("archive.decode_wav_header") => match archive_wav::decode_header(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("archive.wav_track") => match archive_wav::evaluate(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("scheduling.preflight") => match crate::scheduling::evaluate(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("limits.resolve") => match crate::limits::evaluate(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("question.acquire_blocker") => match question_acquire::evaluate(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("question.complete_ready") => match question_acquire::evaluate_completion(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("chat_export.attachment_caption") => {
            if !keys(input, &["kind", "filename", "content_type", "size_decimal"]) {
                return error(id, "invalid_request");
            }
            let (Some(kind), Some(filename), Some(content_type)) = (
                input["kind"].as_str(), input["filename"].as_str(), input["content_type"].as_str(),
            ) else { return error(id, "invalid_request"); };
            let size_decimal = if input["size_decimal"].is_null() {
                None
            } else {
                let Some(size) = input["size_decimal"].as_str() else {
                    return error(id, "invalid_request");
                };
                let digits = size.strip_prefix('-').unwrap_or(size);
                if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                    return error(id, "invalid_request");
                }
                Some(size)
            };
            json!({"caption": crate::chat_export_caption::render(kind, filename, content_type, size_decimal)})
        },
        Some("attachment.project_metadata") => match attachment_presentation::project_metadata(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("mail.normalize_visible_html") => match crate::mail_display::normalize_visible_html(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("mail.project_imap_body") => match crate::mail_display::project_imap_body(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("mail.present_body") => match crate::mail_display::evaluate(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("attachment.presentation") => match attachment_presentation::evaluate(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("group_create.validate_completion") => match crate::group_create_receipt::evaluate(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("telegram_member.validate_readback") => match crate::telegram_member_readback::evaluate(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("whatsapp.validate_original_readback") => match crate::whatsapp_original_readback::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("matrix.validate_original_readback") => match crate::matrix_original_readback::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        Some("delivery.record_reconciliation") => match delivery_command::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        _ => return error(id, "unsupported_operation"),
    };
    json!({"version":1,"request_id":id,"ok":true,"result":result})
}
