use std::collections::BTreeSet;

/// The only supported public MAX attachment URL is the exact sticker host
/// and endpoint. More permissive URL syntax, fragments, duplicate or
/// unknown query keys and private signed/token URLs never cross this boundary.
pub(crate) fn public_sticker_src(value: &str) -> Option<String> {
    const PREFIX: &str = "https://i.oneme.ru/getSmile";
    if value.len() > 4096 || !value.is_ascii() {
        return None;
    }
    let rest = value.strip_prefix(PREFIX)?;
    if rest.is_empty() {
        return Some(value.to_owned());
    }
    let query = rest.strip_prefix('?')?;
    if query.is_empty() {
        return Some(value.to_owned());
    }
    let mut keys = BTreeSet::new();
    for field in query.split('&') {
        let (key, data) = field.split_once('=')?;
        if !matches!(key, "smileId" | "smileType")
            || !keys.insert(key)
            || data.is_empty()
            || !data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
        {
            return None;
        }
    }
    Some(value.to_owned())
}
