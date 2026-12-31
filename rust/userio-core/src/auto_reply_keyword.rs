//! Existing Python keyword matching: literal substring or default full
//! Unicode15 casefold (production Python 3.12), without normalization,
//! whitespace trimming or lexical search substitutions. No regex or I/O.
use crate::search_raw_normalize::default_full_casefold;

pub fn keyword_matches(pattern:&str,sample:&str,insensitive:bool)->bool{
    let sample:String=sample.chars().take(4096).collect();
    if insensitive{
        let text=default_full_casefold(sample.chars(),sample.len());
        let needle=default_full_casefold(pattern.chars(),pattern.len());
        text.contains(needle.as_str())
    }else{
        sample.contains(pattern)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_legacy_literal_casefold_and_unicode_sample_limit(){
        assert!(keyword_matches("ПРИВЕТ","привет",true));
        assert!(keyword_matches("Straße","STRASSE",true));
        assert!(!keyword_matches("é","e\u{301}",true));
        assert!(!keyword_matches("Hello","hello",false));
        assert!(keyword_matches("İ","i\u{307}",true));
        assert!(!keyword_matches("needle",&("я".repeat(4096)+"needle"),true));
        assert!(keyword_matches("needle",&("я".repeat(4090)+"NEEDLE"),true));
    }
}
