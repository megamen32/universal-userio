//! Actual streaming phrase cut. Character offsets match Python Unicode
//! indices; markup spans are supplied by the existing renderer's regex gate.
fn space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}')
}

pub fn voice_phrase_cut(
    text: &str,
    first: bool,
    final_chunk: bool,
    protected: &[(usize, usize)],
) -> Result<i64, &'static str> {
    let chars: Vec<_> = text.chars().collect();
    if chars.len() > 4096 || protected.iter().any(|&(a, b)| a > b || b > chars.len()) {
        return Err("invalid speech phrase bounds");
    }
    let mut cut = chars
        .windows(2)
        .position(|pair| matches!(pair[0], '.' | '!' | '?') && space(pair[1]))
        .map_or(0, |i| i + 1) as i64;
    if first && !final_chunk {
        let mut i = 0;
        let mut count = 0;
        while i < chars.len() {
            while i < chars.len() && space(chars[i]) {
                i += 1;
            }
            let start = i;
            while i < chars.len() && !space(chars[i]) {
                i += 1;
            }
            if i == start || i == chars.len() {
                break;
            }
            count += 1;
            if count > 6 || i > 45 {
                break;
            }
            if count >= 3 && i >= 20 && !protected.iter().any(|&(a, b)| a < i && i < b) {
                if cut == 0 || (i as i64) < cut {
                    cut = i as i64;
                }
                break;
            }
        }
    }
    if (cut == 0 || cut > 160) && chars.len() > 120 {
        if let Some(i) = chars[60..chars.len().min(160)]
            .windows(2)
            .position(|pair| matches!(pair[0], ',' | ';') && space(pair[1]))
        {
            cut = (i + 61) as i64;
        } else {
            // Exact legacy str.rfind(' ',60,120), including -1.
            cut = chars[60..120]
                .iter()
                .rposition(|c| *c == ' ')
                .map_or(-1, |i| (i + 60) as i64);
        }
    }
    Ok(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_unicode_early_and_long_fallback() {
        assert_eq!(
            voice_phrase_cut("Проверены первые данные пользователя ", true, false, &[]),
            Ok(23)
        );
        assert_eq!(
            voice_phrase_cut("Проверены первые данные пользователя ", true, true, &[]),
            Ok(0)
        );
        assert_eq!(voice_phrase_cut("Слово. Другое", false, false, &[]), Ok(6));
        assert_eq!(
            voice_phrase_cut(&"x".repeat(140), false, false, &[]),
            Ok(-1)
        );
    }
}
