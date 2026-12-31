//! Existing private voice caller mode phrases; owner/guest gate remains in handle_call.
fn noun(value: &str) -> bool {
    matches!(value, "размышление" | "размышления")
}
fn state(value: &str) -> bool {
    matches!(value, "включены" | "выключены" | "включено" | "выключено")
}
fn command(words: &[&str]) -> Option<&'static str> {
    let words = words
        .iter()
        .position(|word| {
            !matches!(
                *word,
                "слушай" | "ну" | "да" | "хорошо" | "давай" | "пожалуйста"
            )
        })
        .map_or(&[][..], |index| &words[index..]);
    let (verb, rest) = words.split_first()?;
    let rest = rest.strip_suffix(&["пожалуйста"]).unwrap_or(rest);
    if !matches!(
        rest,
        ["размышление"]
            | ["размышления"]
            | ["глубокое", "размышление"]
            | ["глубокие", "размышления"]
    ) {
        return None;
    }
    match *verb {
        "включи" | "включите" => Some("deep"),
        "выключи" | "выключите" | "отключи" | "отключите" => {
            Some("fast")
        }
        _ => None,
    }
}
fn status(words: &[&str]) -> bool {
    let words = words
        .strip_prefix(&["я", "спрашивал"])
        .or_else(|| words.strip_prefix(&["я", "спрашиваю"]))
        .unwrap_or(words);
    let words = words
        .strip_prefix(&["у", "тебя"])
        .or_else(|| words.strip_prefix(&["у", "вас"]))
        .unwrap_or(words);
    let words = words.strip_prefix(&["сейчас"]).unwrap_or(words);
    let words = words.strip_suffix(&["или", "нет"]).unwrap_or(words);
    match words {
        [first, second] => noun(first) && state(second) || state(first) && noun(second),
        [first, "сейчас", second] => noun(first) && state(second),
        [first, "ли", second] => state(first) && noun(second),
        _ => false,
    }
}
pub fn voice_reasoning_mode(raw: &str, effort: &str) -> (Option<String>, String) {
    // The existing pinned default full casefold is shared with peer identity;
    // unlike search, do not apply NFKC to this exact lexical contract.
    let folded = crate::search_raw_normalize::default_full_casefold(raw.chars(), raw.len())
        .replace('ё', "е");
    let words: Vec<_> = folded
        .split(|c| !('а'..='я').contains(&c))
        .filter(|word| !word.is_empty())
        .collect();
    if let Some(mode) = command(&words) {
        let reply = if mode == "deep" {
            "Включил глубокий режим."
        } else {
            "Переключил на быстрый режим."
        };
        return (Some(mode.into()), reply.into());
    }
    let reply = if !status(&words) {
        ""
    } else if effort == "low" {
        "Сейчас быстрый режим. У этой модели размышления остаются на минимальном уровне."
    } else {
        "Сейчас глубокий режим, с усиленными размышлениями."
    };
    (None, reply.into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_complete_command_and_status() {
        assert_eq!(
            voice_reasoning_mode("Ну, ВКЛЮЧИ размышления, пожалуйста!", "low")
                .0
                .as_deref(),
            Some("deep")
        );
        assert_eq!(
            voice_reasoning_mode("выключите глубокое размышление", "high")
                .0
                .as_deref(),
            Some("fast")
        );
        assert_eq!(
            voice_reasoning_mode("не включи размышления", "low"),
            (None, String::new())
        );
        assert!(voice_reasoning_mode(
            "я спрашивал у вас сейчас включены ли размышления или нет",
            "high"
        )
        .1
        .starts_with("Сейчас глубокий"));
        assert!(voice_reasoning_mode("размышление сейчас выключено", "low")
            .1
            .starts_with("Сейчас быстрый"));
        assert_eq!(
            voice_reasoning_mode("размышления включены сейчас", "high"),
            (None, String::new())
        );
    }
}
