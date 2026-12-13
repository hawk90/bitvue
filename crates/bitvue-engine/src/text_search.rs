//! Case-insensitive substring match shared by the panel text filters (diagnostics, metadata).

/// Whether `haystack` contains `needle` once both are lowercased with Unicode rules
/// (`str::to_lowercase`). An empty `needle` matches every haystack.
pub(crate) fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::contains_ignore_case;

    #[test]
    fn matches_a_substring_regardless_of_case_on_either_side() {
        assert!(contains_ignore_case("Bad TILE size", "tile"));
        assert!(contains_ignore_case("bad tile size", "TILE"));
        assert!(contains_ignore_case("abc", "abc"));
        assert!(contains_ignore_case("abc", ""));
        assert!(contains_ignore_case("", ""));
        assert!(!contains_ignore_case("", "a"));
        assert!(!contains_ignore_case("abc", "abcd"));
        // The haystack is searched, not the needle.
        assert!(!contains_ignore_case("tile", "bad tile"));
        assert!(contains_ignore_case("straße", "STRAẞE"));
    }
}
