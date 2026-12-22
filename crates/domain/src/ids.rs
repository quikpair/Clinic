//! UUIDv7 ids: sortable by time and safe to create on any device while offline.

/// A new UUIDv7 as a lowercase hyphenated string (how every id is stored).
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// True when `s` is a well-formed UUID.
pub fn is_id(s: &str) -> bool {
    uuid::Uuid::parse_str(s).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_sorted() {
        let a = new_id();
        let b = new_id();
        assert_ne!(a, b);
        assert!(a < b, "UUIDv7 made later sorts later");
        assert!(is_id(&a));
        assert!(!is_id("not-an-id"));
    }
}
