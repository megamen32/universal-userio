/// Admitted recognized queue records; never reads audio or submits a model turn.
pub type RecognitionReceipt = (String, Option<f64>, Option<f64>, f64, bool);
pub type RecognitionBatch = RecognitionReceipt;

pub fn voice_recognition_batch(
    rows: Vec<RecognitionReceipt>,
) -> Result<RecognitionBatch, &'static str> {
    // One extracted item plus the existing maxsize=32 recognized queue.
    if rows.is_empty() || rows.len() > 33 {
        return Err("invalid recognized caller batch");
    }
    let mut text = String::new();
    let mut ended: Option<f64> = None;
    let mut oldest: Option<f64> = None;
    let mut first: Option<f64> = None;
    let mut seconds = 0.0;
    let mut rough = false;
    for (index, (value, at, origin, elapsed, small)) in rows.into_iter().enumerate() {
        if at.is_some_and(|v| !v.is_finite())
            || origin.is_some_and(|v| !v.is_finite())
            || !elapsed.is_finite()
            || elapsed < 0.0
        {
            return Err("invalid recognized caller timing");
        }
        if index != 0 {
            text.push('\n');
        }
        text.push_str(&value);
        if let Some(at) = at {
            ended = Some(ended.map_or(at, |v| v.max(at)));
            first = Some(first.map_or(at, |v| v.min(at)));
        }
        if let Some(origin) = origin {
            oldest = Some(oldest.map_or(origin, |v| v.min(origin)));
        }
        seconds += elapsed;
        rough |= small;
    }
    Ok((text, ended, oldest.or(first), seconds, rough))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caller_order_and_temporal_provenance() {
        let result = voice_recognition_batch(vec![
            ("Первый".into(), Some(8.), Some(4.), 0.25, true),
            ("Второй".into(), Some(6.), Some(2.), 0.5, false),
        ])
        .unwrap();
        assert_eq!(
            result,
            ("Первый\nВторой".into(), Some(8.), Some(2.), 0.75, true)
        );
        let result = voice_recognition_batch(vec![
            ("A".into(), Some(8.), None, 0., false),
            ("B".into(), Some(6.), None, 0., false),
        ])
        .unwrap();
        assert_eq!(result, ("A\nB".into(), Some(8.), Some(6.), 0., false));
        assert!(voice_recognition_batch(vec![]).is_err());
    }
}
