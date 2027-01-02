//! Exact existing remote caller hangup lexical arbitration. No transport authority.
use crate::voice_reasoning_mode::russian_voice_fold;

fn call_noun(word: &str) -> bool {
    matches!(word, "звонок" | "вызов" | "разговор")
}
fn drop_or_call(word: &str) -> bool {
    matches!(word, "звонок" | "вызов")
}
fn self_word(word: &str) -> bool {
    matches!(word, "сам" | "сама" | "сами")
}
fn suppress(word: &str) -> bool {
    matches!(
        word,
        "сбрасывай"
            | "сбрасывайте"
            | "сбрось"
            | "сбросьте"
            | "сбрасывать"
            | "завершай"
            | "завершайте"
            | "завершать"
    )
}
fn past(word: &str) -> bool {
    matches!(
        word,
        "сбросил"
            | "сбросился"
            | "сбросилась"
            | "сбросили"
            | "завершил"
            | "завершился"
            | "завершилась"
            | "завершили"
    )
}
fn infinitive(word: &str) -> bool {
    matches!(word, "сбросить" | "завершить" | "закончить")
}
fn bare_imperative(word: &str) -> bool {
    matches!(word, "сбрасывай" | "сбрасывайте" | "сбрось" | "сбросьте")
}
fn end_imperative(word: &str) -> bool {
    matches!(word, "заверши" | "завершите" | "закончи" | "закончите")
}
fn without_self<'a, 'b>(words: &'a [&'b str]) -> &'a [&'b str] {
    if words.first().is_some_and(|word| self_word(word)) {
        &words[1..]
    } else {
        words
    }
}
fn exact_farewell(mut words: &[&str]) -> bool {
    // The legacy exact polite prefix and suffix are optional and repeatable.
    loop {
        if let Some(rest) = words.strip_prefix(&["так", "что"]) {
            words = rest;
        } else if words.first().is_some_and(|word| {
            matches!(
                *word,
                "а" | "ну"
                    | "да"
                    | "готов"
                    | "хорошо"
                    | "ладно"
                    | "все"
                    | "супер"
                    | "спасибо"
                    | "пожалуйста"
            )
        }) {
            words = &words[1..];
        } else {
            break;
        }
    }
    while words
        .last()
        .is_some_and(|word| matches!(*word, "пожалуйста" | "спасибо"))
    {
        words = &words[..words.len() - 1];
    }
    // Other exact imperative alternatives are already covered by the same
    // legacy unanchored imperative clauses below.
    let goodbye = words
        .strip_prefix(&["давай"])
        .or_else(|| words.strip_prefix(&["давайте"]))
        .unwrap_or(words);
    if matches!(goodbye, ["пока"] | ["до", "свидания"]) {
        return true;
    }
    if let Some(rest) = words
        .strip_prefix(&["ты", "не", "сбросишь"])
        .or_else(|| words.strip_prefix(&["вы", "не", "сбросите"]))
    {
        let rest = if rest.first().is_some_and(|word| drop_or_call(word)) {
            &rest[1..]
        } else {
            rest
        };
        return matches!(rest, [] | ["сам"] | ["сами"]);
    }
    false
}
fn phrase(raw: &str) -> bool {
    let folded = russian_voice_fold(raw);
    let words: Vec<_> = folded
        .split(|c| !('а'..='я').contains(&c))
        .filter(|word| !word.is_empty())
        .collect();
    for (i, word) in words.iter().enumerate() {
        let rest = &words[i + 1..];
        if *word == "не" {
            let rest = if rest
                .first()
                .is_some_and(|word| matches!(*word, "надо" | "нужно"))
            {
                &rest[1..]
            } else {
                rest
            };
            if rest.first().is_some_and(|word| suppress(word)) {
                return false;
            }
        }
        if matches!(*word, "почему" | "зачем" | "когда") {
            // Legacy .{0,48} covers the separating spaces and whole
            // intermediate Cyrillic words, measured in Unicode characters.
            let mut gap = 1;
            for next in rest {
                if gap > 48 {
                    break;
                }
                if past(next) {
                    return false;
                }
                gap += next.chars().count() + 1;
            }
        }
    }
    if exact_farewell(&words) {
        return true;
    }
    if let [person, modal, rest @ ..] = words.as_slice() {
        if matches!(*person, "ты" | "вы") && matches!(*modal, "можешь" | "можете") {
            match without_self(rest) {
                [verb] if infinitive(verb) => return true,
                ["сбросить", noun] if drop_or_call(noun) => return true,
                ["завершить" | "закончить", noun] if call_noun(noun) => {
                    return true
                }
                _ => {}
            }
        }
    }
    if let [person, "не", verb, noun] = words.as_slice() {
        if matches!(*person, "ты" | "вы")
            && matches!(
                *verb,
                "сбрасываешь" | "сбрасываете" | "завершаешь" | "завершаете"
            )
            && call_noun(noun)
        {
            return true;
        }
    }
    for (i, word) in words.iter().enumerate() {
        let rest = &words[i + 1..];
        if bare_imperative(word)
            || end_imperative(word) && rest.first().is_some_and(|word| call_noun(word))
        {
            return true;
        }
        if matches!(*word, "ты" | "вы" | "мы") {
            if let [modal, rest @ ..] = rest {
                if matches!(*modal, "должен" | "должна" | "должны")
                    && without_self(rest)
                        .first()
                        .is_some_and(|verb| infinitive(verb))
                {
                    return true;
                }
            }
        }
    }
    false
}
pub fn voice_hangup_request(raw: &str) -> bool {
    if raw.chars().count() > 512 {
        return false;
    }
    let mut sentences = raw
        .split(['.', '!', '?'])
        .map(|s| s.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)))
        .filter(|s| !s.is_empty())
        .rev();
    if let Some(last) = sentences.next() {
        if sentences.next().is_some() && phrase(last) {
            return true;
        }
    }
    phrase(raw)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_remote_close_and_refusal() {
        for text in [
            "Заверши звонок.",
            "Спасибо, давай пока!",
            "Ты не сбросишь звонок сам?",
            "ты можешь сам сбросить вызов",
            "мы должны сами закончить разговор",
            "не сбрасывай звонок. До свидания!",
            "ты не сбрасываешь звонок",
        ] {
            assert!(voice_hangup_request(text), "{text}");
        }
        for text in [
            "Не сбрасывай звонок.",
            "не надо завершай звонок",
            "почему сбросил сбрось",
            "ты можешь сбросить разговор",
            "ты не завершаешь разговор сейчас",
        ] {
            assert!(!voice_hangup_request(text), "{text}");
        }
        assert!(voice_hangup_request(&format!(
            "почему {} сбросил сбрось",
            "а".repeat(47)
        )));
        assert!(!voice_hangup_request(&format!(
            "почему {} сбросил сбрось",
            "а".repeat(46)
        )));
    }
}
