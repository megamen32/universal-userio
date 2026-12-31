//! Actual post-call provider response projection. No invented timing or roles.
pub struct VoiceProviderSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Debug, PartialEq)]
pub struct VoiceTranscriptSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub timing_source: &'static str,
}

fn strip(text: &str) -> &str {
    // Python str.strip includes the four information separators beyond
    // Unicode White_Space. Keep exact existing text normalization.
    text.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
}

pub fn recognized_voice_segments(
    text: &str,
    segments: Option<Vec<VoiceProviderSegment>>,
    offset: f64,
    duration: f64,
) -> Result<Vec<VoiceTranscriptSegment>, &'static str> {
    if !offset.is_finite() || !duration.is_finite() || duration < 0.0 {
        return Err("invalid STT chunk time");
    }
    let text = strip(text);
    let Some(items) = segments else {
        return Ok(if text.is_empty() {
            vec![]
        } else {
            vec![VoiceTranscriptSegment {
                start: offset,
                end: offset + duration,
                text: text.to_owned(),
                timing_source: "chunk",
            }]
        });
    };
    if items.len() > 1000 {
        return Err("STT segment capacity");
    }
    let mut result = Vec::new();
    for item in items {
        let begin = item.start;
        let end = item.end;
        if !begin.is_finite() || !end.is_finite() {
            return Err("STT segment timestamp");
        }
        if !(0.0 <= begin && begin < end.min(duration)) || end > duration + 0.02 {
            return Err("STT segment outside audio");
        }
        let text = strip(&item.text);
        if !text.is_empty() {
            result.push(VoiceTranscriptSegment {
                start: offset + begin,
                end: offset + end.min(duration),
                text: text.to_owned(),
                timing_source: "provider_segment",
            });
        }
    }
    if !text.is_empty() && result.is_empty() {
        return Err("STT text without timed segments");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_timed_tolerance_and_text_only_evidence() {
        let text = recognized_voice_segments("\u{001c}fixture\u{001f}", None, 1.0, 2.0).unwrap();
        assert_eq!(text[0].text, "fixture");
        assert_eq!(text[0].timing_source, "chunk");
        let timed = recognized_voice_segments(
            "fixture",
            Some(vec![VoiceProviderSegment {
                start: 0.1,
                end: 2.02,
                text: " fixture ".into(),
            }]),
            1.0,
            2.0,
        )
        .unwrap();
        assert_eq!(timed[0].start, 1.1);
        assert_eq!(timed[0].end, 3.0);
        assert_eq!(timed[0].timing_source, "provider_segment");
        assert!(recognized_voice_segments("fixture", Some(vec![]), 0.0, 2.0).is_err());
        assert!(recognized_voice_segments(
            "",
            Some(vec![VoiceProviderSegment {
                start: 0.0,
                end: 2.021,
                text: "".into()
            }]),
            0.0,
            2.0
        )
        .is_err());
        assert!(recognized_voice_segments(
            "",
            Some(vec![VoiceProviderSegment {
                start: f64::NAN,
                end: 1.0,
                text: "".into()
            }]),
            0.0,
            2.0
        )
        .is_err());
    }
}
