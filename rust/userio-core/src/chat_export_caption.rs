//! Chat-export display caption from already selected, normalized metadata.
//! The caller decides whether an attachment is visible and whether to add a link.

pub(crate) fn render(
    kind: &str,
    filename: &str,
    content_type: &str,
    size_decimal: Option<&str>,
) -> String {
    let label = match kind {
        "photo" => "фото",
        "image" => "изображение",
        "video" => "видео",
        "audio" => "аудио",
        "voice" => "голосовое",
        "sticker" => "стикер",
        "document" => "документ",
        "file" => "файл",
        "webpage" => "ссылка",
        _ => kind,
    };
    let mut details: Vec<String> = [filename, content_type]
        .into_iter()
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    if let Some(size) = size_decimal {
        details.push(format!("{size} Б"));
    }
    if details.is_empty() {
        format!("[{label}]")
    } else {
        format!("[{label}: {}]", details.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn caption_uses_display_metadata_only() {
        assert_eq!(
            render("document", "Пример №1.pdf", "application/pdf", Some("37")),
            "[документ: Пример №1.pdf, application/pdf, 37 Б]"
        );
        assert_eq!(render("photo", "", "", None), "[фото]");
        assert_eq!(
            render("unknown", "", "text/plain", None),
            "[unknown: text/plain]"
        );
    }

    #[test]
    fn command_returns_a_correlated_caption_with_no_effect_fields() {
        use serde_json::json;
        let mut request = json!({
            "version": 1, "request_id": "caption", "operation": "chat_export.attachment_caption",
            "input": {"kind": "document", "filename": "demo.pdf",
                      "content_type": "", "size_decimal": "37"}
        });
        assert_eq!(
            crate::command::execute_pure(&request),
            json!({"version": 1, "request_id": "caption", "ok": true,
                   "result": {"caption": "[документ: demo.pdf, 37 Б]"}})
        );
        request["input"]["size_decimal"] = json!("invalid");
        assert_eq!(
            crate::command::execute_pure(&request),
            json!({"version": 1, "request_id": "caption", "ok": false,
                   "error": {"code": "invalid_request"}})
        );
    }

    #[test]
    fn decimal_lexeme_retains_existing_python_integer_display() {
        assert_eq!(
            render("file", "x", "", Some("1237940039285380274899124224")),
            "[файл: x, 1237940039285380274899124224 Б]"
        );
        assert_eq!(render("sticker", "", "", Some("-7")), "[стикер: -7 Б]");
        assert_eq!(render("file", "", "", Some("0")), "[файл: 0 Б]");
    }
}
