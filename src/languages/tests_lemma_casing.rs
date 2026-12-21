#[cfg(test)]
mod lemma_casing_tests {
    use super::{capitalize_first_letter, normalize_lemma_casing};

    #[test]
    fn english_nouns_lowercase() {
        assert_eq!(normalize_lemma_casing("en", "noun", "Monastery"), "monastery");
        assert_eq!(normalize_lemma_casing("en", "verb", "Deceive"), "deceive");
    }

    #[test]
    fn german_nouns_capitalized() {
        assert_eq!(normalize_lemma_casing("de", "noun", "schiff"), "Schiff");
        assert_eq!(normalize_lemma_casing("de", "noun", "SCHIFF"), "Schiff");
        assert_eq!(normalize_lemma_casing("de", "noun", "übernachtung"), "Übernachtung");
    }

    #[test]
    fn german_non_nouns_lowercase() {
        assert_eq!(normalize_lemma_casing("de", "verb", "Gehen"), "gehen");
        assert_eq!(normalize_lemma_casing("de", "adjective", "Schön"), "schön");
        assert_eq!(normalize_lemma_casing("de", "adverb", "Oft"), "oft");
    }

    #[test]
    fn japanese_unchanged() {
        assert_eq!(normalize_lemma_casing("ja", "noun", "寿司"), "寿司");
        assert_eq!(normalize_lemma_casing("ja", "noun", "Sushi"), "Sushi");
    }

    #[test]
    fn capitalize_skips_non_letters() {
        assert_eq!(capitalize_first_letter("123abc"), "123Abc");
    }
}
