//! The ordinary live recognition policy: reject only specific quiet artifacts.
//! Fixed native 8 kHz 16-bit input from the retained caller recognition carry.
use crate::{search_provider_link::python312_alnum, voice_reasoning_mode::russian_voice_fold};

fn measure(pcm: &[u8]) -> (f64, f64) {
    // Match Python array("h") and its short final frame; ignore an odd byte.
    let even = &pcm[..pcm.len() / 2 * 2];
    let mut levels: Vec<f64> = even
        .chunks(320)
        .map(|frame| {
            let sum: u64 = frame
                .chunks_exact(2)
                .map(|pair| {
                    let sample = i64::from(i16::from_ne_bytes([pair[0], pair[1]]));
                    (sample * sample) as u64
                })
                .sum();
            (sum as f64 / (frame.len() / 2) as f64).sqrt()
        })
        .collect();
    if levels.is_empty() {
        return (0., 0.);
    }
    levels.sort_unstable_by(f64::total_cmp);
    let level = levels[((levels.len() as f64 * 0.9) as usize).min(levels.len() - 1)];
    let voiced = levels.iter().filter(|value| **value >= 80.).count() as f64 * 0.02;
    (level, voiced)
}
fn credits(words: &[&str]) -> bool {
    if matches!(
        words,
        ["продолжение", "следует"] | ["dimatorzok"] | ["диматорзок"]
    ) {
        return true;
    }
    if let ["спасибо", "за", last] = words {
        return last.starts_with("просмотр");
    }
    match words {
        ["подписывайтесь", "на", last] | ["подписывайтесь", "на", "наш", last] => {
            return last.starts_with("канал")
        }
        _ => {}
    }
    let words = if words
        .first()
        .is_some_and(|word| matches!(*word, "редактор" | "корректор"))
    {
        &words[1..]
    } else {
        words
    };
    if let [first, rest @ ..] = words {
        if first.starts_with("субтитр") {
            let verb = |word: &&str| {
                [
                    "сделал",
                    "создавал",
                    "делал",
                    "подготовил",
                    "выполнил",
                    "редактировал",
                ]
                .iter()
                .any(|stem| word.starts_with(stem))
            };
            return rest.first().is_some_and(verb) || rest.get(1).is_some_and(verb);
        }
    }
    false
}
pub fn voice_recognition_quality(text: &str, pcm: &[u8]) -> bool {
    let folded = russian_voice_fold(text);
    // Python re.sub([^\w\s], " ", ...) then split: any non-word separates.
    let words: Vec<_> = folded
        .split(|c| c != '_' && !python312_alnum(c))
        .filter(|word| !word.is_empty())
        .collect();
    let (level, voiced) = measure(pcm);
    if credits(&words) {
        return level >= 800.;
    }
    if matches!(
        words.as_slice(),
        ["спасибо"] | ["спасибо", "большое" | "вам"] | ["благодарю"]
    ) {
        return level >= 300. && voiced >= 0.2;
    }
    true
}
#[cfg(test)]
mod tests {
    use super::*;
    fn pcm(level: i16, frames: usize) -> Vec<u8> {
        (0..frames * 80)
            .flat_map(|_| {
                level
                    .to_ne_bytes()
                    .into_iter()
                    .chain((-level).to_ne_bytes())
            })
            .collect()
    }
    #[test]
    fn exact_rms_and_known_phrase_only() {
        assert!(!voice_recognition_quality("Спасибо.", &pcm(299, 12)));
        assert!(!voice_recognition_quality("Спасибо.", &pcm(300, 9)));
        assert!(voice_recognition_quality("Спасибо.", &pcm(300, 10)));
        assert!(!voice_recognition_quality(
            "Субтитры автор_42 сделала",
            &pcm(799, 12)
        ));
        assert!(voice_recognition_quality(
            "Субтитры автор_42 сделала",
            &pcm(800, 12)
        ));
        assert!(voice_recognition_quality(
            "Спасибо, всё понятно",
            &pcm(60, 12)
        ));
        assert!(voice_recognition_quality("Обычная речь", &[]));
    }
}
