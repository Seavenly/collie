//! Case-insensitive literal search shared by Chat and Review. Callers
//! decide whether to trim whitespace and how to display the matched text.
use std::ops::Range;

pub(crate) struct LiteralQuery {
    needle: String,
    needle_ascii: bool,
    ascii: String,
}

impl LiteralQuery {
    pub(crate) fn new(text: &str) -> Self {
        let needle = text.to_lowercase();
        Self {
            needle_ascii: needle.is_ascii(),
            needle,
            ascii: String::new(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.needle.is_empty()
    }

    pub(crate) fn matches(&mut self, source: &str) -> bool {
        self.find(source).is_some()
    }

    fn find(&mut self, source: &str) -> Option<usize> {
        if !source.is_ascii() {
            // Whole-string lowercasing handles context such as Greek final sigma.
            return source.to_lowercase().find(&self.needle);
        }
        if !self.needle_ascii {
            return None;
        }
        self.ascii.clear();
        self.ascii.push_str(source);
        self.ascii.make_ascii_lowercase();
        self.ascii.find(&self.needle)
    }

    /// Original UTF-8 bytes, including the whole character even when only
    /// part of its lowercase expansion matched.
    pub(crate) fn first_range(&mut self, source: &str) -> Option<Range<usize>> {
        let start = self.find(source)?;
        let end = start + self.needle.len();
        if source.is_ascii() || self.is_empty() {
            return Some(start..end);
        }
        let mut lowered = 0;
        let mut source_start = None;
        for (byte, character) in source.char_indices() {
            lowered += character.to_lowercase().map(char::len_utf8).sum::<usize>();
            if lowered > start {
                let from = *source_start.get_or_insert(byte);
                if lowered >= end {
                    return Some(from..byte + character.len_utf8());
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_query_keeps_unicode_case_matching_without_copying_ascii_misses() {
        let mut accented = LiteralQuery::new("CAFÉ");
        assert!(!accented.matches("cafe"));
        assert!(accented.ascii.is_empty());
        assert!(accented.matches("served in the café"));
        assert!(LiteralQuery::new("K").matches("K changes"));
        assert!(LiteralQuery::new("patch").matches("PATCH 01"));
    }

    #[test]
    fn reused_search_buffer_preserves_case_folding_and_literal_whitespace() {
        for pattern in ["token_", "τελος", "İST", "résumé", "  a", "\t"] {
            let mut query = LiteralQuery::new(pattern);
            for source in [
                "TOKEN_42",
                "ΤΕΛΟΣ",
                "İstanbul",
                "SYS Résumé",
                "   a",
                "\ta",
                "empty",
            ] {
                assert_eq!(
                    query.matches(source),
                    source.to_lowercase().contains(&pattern.to_lowercase()),
                    "{pattern:?} in {source:?}"
                );
            }
        }
    }
    #[test]
    fn folded_matches_refer_to_original_utf8_bytes() {
        for (text, query, expected) in [
            ("İstanbul test", "test", "test"),
            ("Kelvin", "kelvin", "Kelvin"),
            ("hello İ", "i", "İ"),
            ("İ", "\u{307}", "İ"),
            ("👋 Café", "café", "Café"),
        ] {
            assert_eq!(
                &text[LiteralQuery::new(query).first_range(text).unwrap()],
                expected
            );
        }
    }
}
