//! Deterministic read-only MIME hints for a basename in VK document metadata.
//! The legacy backend delegates to Python mimetypes.guess_type. Its strict
//! defaults and active OS registry do not always agree, so pin only values
//! observed to agree and explicitly refuse every other nonempty suffix.
#[path = "vk_personal_doc_mime_registry.rs"]
mod registry;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum MimeError {
    AmbiguousFilename,
    UnverifiedSuffix,
}

/// Python posixpath.splitext treats dotfiles without any preceding non-dot
/// character as lacking a suffix; an ordinary final dot is a suffix.
fn splitext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if name[..i].chars().any(|ch| ch != '.') => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

fn type_suffix(name: &str) -> String {
    let (base, ext) = splitext(name);
    let lower = ext.to_lowercase();
    // CPython's suffix_map expands these case-insensitively. The encoded
    // suffix is stripped exactly once before looking up the MIME type.
    match lower.as_str() {
        ".svgz" => return ".svg".to_owned(),
        ".tgz" | ".taz" | ".tz" | ".tbz2" | ".txz" => return ".tar".to_owned(),
        _ => {}
    }
    // CPython's encodings_map is case-sensitive, even though its MIME type
    // lookup is case-insensitive. Uppercase .GZ may have an OS-specific type.
    if matches!(ext, ".gz" | ".Z" | ".bz2" | ".xz" | ".br") {
        splitext(base).1.to_lowercase()
    } else {
        lower
    }
}

pub(super) fn document_mime(filename: &str) -> Result<&'static str, MimeError> {
    // Metadata title is a basename, not a local path, URL or data scheme.
    // Python can derive an arbitrary MIME from a data: URL's media type.
    if filename
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | ':'))
    {
        return Err(MimeError::AmbiguousFilename);
    }
    let ext = type_suffix(filename);
    if let Ok(index) = registry::STABLE.binary_search_by(|(key, _)| key.cmp(&ext.as_str())) {
        return Ok(registry::STABLE[index].1);
    }
    if ext.is_empty() || ext == "." {
        return Ok("application/octet-stream");
    }
    // Another OS/profile may map an unverified suffix differently.
    // Do not guess its MIME or silently label it opaque binary data.
    Err(MimeError::UnverifiedSuffix)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_is_sorted_and_stable_values_roundtrip() {
        assert!(registry::STABLE
            .windows(2)
            .all(|pair| pair[0].0 < pair[1].0));
        for (ext, mime) in registry::STABLE {
            // Suffix/encoding aliases are intentionally handled before type
            // lookup: only direct non-alias type keys should roundtrip.
            let name = format!("fixture{ext}");
            if type_suffix(&name) == *ext {
                assert_eq!(document_mime(&name), Ok(*mime));
            }
        }
    }
}
