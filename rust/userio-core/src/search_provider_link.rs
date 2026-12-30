//! Display-only Telegram provider-link classifier from Python search.provider_link.
//! No navigation, provider call, account lookup, URL grant, or authority.
//! Inputs are the normalized nullable TEXT columns of the already-scoped row.
//! Production Python 3.12 pins Unicode 15.0; Rust's inherent is_alphanumeric
//! uses a different property (Alphabetic includes some combining marks) and
//! toolchain Unicode version. Keep the general-category data pinned to 15.0.

use unicode_general_category::{get_general_category, GeneralCategory};

pub(crate) fn python312_alnum(ch: char) -> bool {
    use GeneralCategory::*;
    matches!(
        get_general_category(ch),
        UppercaseLetter
            | LowercaseLetter
            | TitlecaseLetter
            | ModifierLetter
            | OtherLetter
            | DecimalNumber
            | LetterNumber
            | OtherNumber
    )
}

pub(crate) fn prepare_provider_link(source: Option<&str>, username: Option<&str>) -> String {
    if source != Some("telegram") {
        return String::new();
    }
    let username = username.unwrap_or("").trim_start_matches('@');
    let mut has_alnum = false;
    for ch in username.chars() {
        if ch == '_' {
            continue;
        }
        if !python312_alnum(ch) {
            return String::new();
        }
        has_alnum = true;
    }
    if has_alnum {
        format!("https://t.me/{username}")
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn exact_python_provider_link_fixture() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/search_provider_link.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            assert_eq!(
                prepare_provider_link(case["source"].as_str(), case["username"].as_str()),
                case["expected_python312"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
    }
}
