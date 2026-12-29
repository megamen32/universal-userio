//! Pure MCP media presentation flags based on already normalized MIME and suffix.
//! File bytes, signatures, size limits, authorization and extraction stay in
//! the existing bounded effect runner.
use serde_json::{json, Value};

pub(crate) fn evaluate(input: &Value) -> Option<Value> {
    if !crate::command::keys(input, &["mime", "suffix"]) {
        return None;
    }
    let mime = input["mime"].as_str()?;
    let suffix = input["suffix"].as_str()?;
    let image = matches!(mime, "image/png" | "image/jpeg" | "image/webp" | "image/gif");
    let video = matches!(mime, "video/mp4" | "video/quicktime" | "video/webm" | "video/x-matroska")
        || matches!(suffix, ".mp4" | ".mov" | ".webm" | ".mkv");
    let text = matches!(
        mime, "text/plain" | "text/markdown" | "text/html" | "text/xml" |
        "application/json" | "application/xml"
    ) || matches!(
        suffix, ".txt" | ".md" | ".markdown" | ".rst" | ".json" | ".xml" | ".html" | ".htm" |
        ".log" | ".srt" | ".vtt" | ".ass" | ".yaml" | ".yml" | ".ini" | ".conf" |
        ".toml" | ".py" | ".js" | ".ts" | ".sh" | ".bat" | ".sql"
    );
    let document = matches!(
        mime, "application/pdf" | "application/rtf" | "text/rtf" | "application/msword" |
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" |
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" |
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" |
        "application/vnd.oasis.opendocument.text" | "application/vnd.oasis.opendocument.spreadsheet" |
        "application/vnd.oasis.opendocument.presentation" | "application/epub+zip" | "text/csv"
    ) || matches!(
        suffix, ".pdf" | ".doc" | ".docx" | ".docm" | ".xls" | ".xlsx" | ".xlsm" | ".xlsb" |
        ".ppt" | ".pptx" | ".pptm" | ".pps" | ".ppsx" | ".ppsm" | ".pot" | ".odt" | ".ods" | ".odp" |
        ".rtf" | ".epub" | ".csv" | ".tsv"
    );
    Some(json!({"image": image, "video": video, "text": text, "document": document}))
}

/// Display-only metadata returned by the already selected connector. The size
/// uses a decimal lexeme so the existing Python nonnegative integer contract
/// is preserved even beyond a machine integer. No file or URL enters this DTO.
pub(crate) fn project_metadata(input: &Value) -> Option<Value> {
    if !crate::command::keys(input, &["filename", "content_type", "size_decimal"]) {
        return None;
    }
    let filename = input["filename"].as_str()?;
    let content_type = input["content_type"].as_str()?;
    let size = input["size_decimal"].as_str()?;
    if size.is_empty() || (size.len() > 1 && size.starts_with('0'))
        || !size.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(json!({"filename":filename,"content_type":content_type,"size_decimal":size}))
}
