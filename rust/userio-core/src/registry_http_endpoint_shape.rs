//! Shared exact endpoint shape predicate of the existing native HTTP read
//! constructors. Pure URL metadata only; no transport or authorization.
use url::Url;

pub(crate) fn valid_read_endpoint(origin: &Url) -> bool {
    matches!(origin.scheme(), "http" | "https")
        && origin.has_host()
        && origin.username().is_empty()
        && origin.password().is_none()
        && origin.query().is_none()
        && origin.fragment().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_existing_constructor_predicates() {
        for raw in [
            "https://fixture.invalid",
            "http://fixture.invalid:80/path",
            "http://[::1]:8080/path",
            "https://fixture.invalid/a@b",
            "ftp://fixture.invalid",
            "file:///fictional",
            "mailto:fictional",
            "http://u@fixture.invalid",
            "http://u:p@fixture.invalid",
            "https://fixture.invalid?",
            "https://fixture.invalid#",
        ] {
            let origin = Url::parse(raw).unwrap();
            let old_matrix_sms = matches!(origin.scheme(), "http" | "https")
                && origin.has_host()
                && origin.username().is_empty()
                && origin.password().is_none()
                && origin.query().is_none()
                && origin.fragment().is_none();
            let old_whatsapp = matches!(origin.scheme(), "http" | "https")
                && origin.host().is_some()
                && origin.username().is_empty()
                && origin.password().is_none()
                && origin.query().is_none()
                && origin.fragment().is_none();
            assert_eq!(valid_read_endpoint(&origin), old_matrix_sms);
            assert_eq!(valid_read_endpoint(&origin), old_whatsapp);
        }
    }
}

/// Exact legacy registry URL-base validation, also used by the retained
/// private read-store constructor. No path or URL output outside its caller.
pub(crate) fn registry_endpoint_shape(raw: &str) -> Option<&str> {
    let (scheme, rest) = raw.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || raw.contains('\\')
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let parsed = Url::parse(raw).ok()?;
    if !valid_read_endpoint(&parsed) {
        return None;
    }
    Some(raw.trim_end_matches('/'))
}
