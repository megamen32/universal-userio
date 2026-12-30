//! Pure, non-authority ASCII comparison primitive shared by private configured
//! authentication stages. No credential lookup, match receipt or grant.
use subtle::ConstantTimeEq;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NonAsciiComparison;

/// Preserve Python's ASCII-only string comparison refusal. The result is
/// just equality, never a verified account, route eligibility or permission.
pub fn compare_ascii(presented: &str, expected: &str) -> Result<bool, NonAsciiComparison> {
    if !presented.is_ascii() || !expected.is_ascii() {
        return Err(NonAsciiComparison);
    }
    Ok(bool::from(presented.as_bytes().ct_eq(expected.as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_ascii_equality_and_non_ascii_refusal() {
        assert_eq!(compare_ascii("fictional", "fictional"), Ok(true));
        assert_eq!(compare_ascii("Fictional", "fictional"), Ok(false));
        assert_eq!(compare_ascii("fictional ", "fictional"), Ok(false));
        assert_eq!(compare_ascii("", ""), Ok(true));
        assert_eq!(
            compare_ascii("fictional-é", "fictional"),
            Err(NonAsciiComparison)
        );
        assert_eq!(
            compare_ascii("fictional", "fictional-é"),
            Err(NonAsciiComparison)
        );
    }
}
