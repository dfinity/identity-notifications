//! What members and channels are called. A member's name is claimed by a
//! principal and is unique among the names claimed: a second Alice is
//! Alice_1, a third Alice_2. A channel's name is unique among the channels.

/// Characters, not bytes. A longer name is cut, not refused.
pub const MAX_NAME_CHARS: usize = 32;

/// Whether a character changes nothing anybody sees in a name, or changes how
/// the rest is ordered: controls, bidirectional formatting and zero-width
/// characters. A name that differs from another only in these would look the
/// same as it.
pub fn is_hidden(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// A name as it is kept and shown: without hidden characters, without the
/// whitespace around it, and at most `max` characters long.
pub fn visible(wanted: &str, max: usize) -> String {
    let shown: String = wanted.chars().filter(|c| !is_hidden(*c)).collect();
    let cut: String = shown.trim().chars().take(max).collect();
    cut.trim_end().to_string()
}

/// What two names are compared under: the same key, the same name.
pub fn key(name: &str) -> String {
    name.to_lowercase()
}

/// The name given to somebody who asked for `wanted`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assigned {
    pub name: String,
    /// The key the suffixes for this name are counted under, and the next
    /// suffix to try there; none where the name was free as asked.
    pub next_suffix: Option<(String, u64)>,
}

/// The name to give somebody who asked for `wanted`: as written where its key
/// is free, otherwise the first free one of `wanted_n`, counting from
/// `first_suffix`, the suffix after the last one given for this name. The
/// name is cut so that it and its suffix fit [`MAX_NAME_CHARS`].
///
/// `None` where nothing visible is left.
pub fn assign(
    wanted: &str,
    is_taken: impl Fn(&str) -> bool,
    first_suffix: impl Fn(&str) -> u64,
) -> Option<Assigned> {
    let base = visible(wanted, MAX_NAME_CHARS);
    if base.is_empty() {
        return None;
    }
    if !is_taken(&key(&base)) {
        return Some(Assigned {
            name: base,
            next_suffix: None,
        });
    }
    let counted = key(&base);
    (first_suffix(&counted).max(1)..).find_map(|n| {
        let suffix = format!("_{n}");
        let room = MAX_NAME_CHARS.saturating_sub(suffix.chars().count());
        let cut: String = base.chars().take(room).collect();
        let candidate = format!("{}{suffix}", cut.trim_end());
        (!is_taken(&key(&candidate))).then(|| Assigned {
            name: candidate,
            next_suffix: Some((counted.clone(), n + 1)),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::BTreeSet;

    fn taken(names: &[&str]) -> impl Fn(&str) -> bool {
        let keys: BTreeSet<String> = names.iter().map(|name| key(name)).collect();
        move |candidate| keys.contains(candidate)
    }

    fn from_one(_: &str) -> u64 {
        1
    }

    fn name_for(wanted: &str, names: &[&str]) -> Option<String> {
        assign(wanted, taken(names), from_one).map(|assigned| assigned.name)
    }

    #[test]
    fn a_free_name_is_given_as_written() {
        assert_eq!(name_for("Alice", &[]), Some("Alice".to_string()));
        assert_eq!(
            name_for("  Alice ", &["Bob"]),
            Some("Alice".to_string()),
            "surrounding whitespace is not part of the name"
        );
    }

    #[test]
    fn a_taken_name_gets_the_first_free_subscript() {
        assert_eq!(name_for("Alice", &["Alice"]), Some("Alice_1".to_string()));
        assert_eq!(
            name_for("Alice", &["Alice", "Alice_1", "Alice_3"]),
            Some("Alice_2".to_string())
        );
    }

    #[test]
    fn case_does_not_tell_names_apart() {
        assert_eq!(name_for("alice", &["Alice"]), Some("alice_1".to_string()));
        assert_eq!(key("Alice"), key("ALICE"));
        assert_ne!(key("Alice"), key("Alicia"));
    }

    #[test]
    fn nothing_is_not_a_name_and_a_long_one_is_cut() {
        assert_eq!(name_for("   ", &[]), None);
        let long = "x".repeat(MAX_NAME_CHARS + 5);
        assert_eq!(
            name_for(&long, &[]).map(|name| name.chars().count()),
            Some(MAX_NAME_CHARS)
        );
    }

    #[test]
    fn hidden_characters_do_not_make_a_name_another() {
        for disguised in [
            "Alice\u{200B}",
            "\u{202E}Alice",
            "Al\u{2066}ice\u{2069}",
            "Alice\u{FEFF}",
            "Ali\u{0007}ce",
        ] {
            assert_eq!(
                name_for(disguised, &["Alice"]),
                Some("Alice_1".to_string()),
                "{disguised:?} is Alice"
            );
        }
        assert_eq!(name_for("\u{200B}\u{200D}", &[]), None, "nothing visible");
    }

    #[test]
    fn a_suffix_fits_within_the_limit() {
        let full = "x".repeat(MAX_NAME_CHARS);
        let name = name_for(&full, &[&full]).unwrap();
        assert_eq!(name.chars().count(), MAX_NAME_CHARS);
        assert!(name.ends_with("_1"));

        let tenth = assign(&full, taken(&[&full]), |_| 10).unwrap().name;
        assert_eq!(tenth.chars().count(), MAX_NAME_CHARS);
        assert!(tenth.ends_with("_10"));
    }

    #[test]
    fn the_counter_spares_a_claim_the_names_already_given() {
        let lookups = Cell::new(0);
        let is_taken = |candidate: &str| {
            lookups.set(lookups.get() + 1);
            candidate == "alice"
                || candidate
                    .strip_prefix("alice_")
                    .and_then(|n| n.parse::<u64>().ok())
                    .is_some_and(|n| n < 500)
        };
        let assigned = assign("Alice", is_taken, |_| 500).unwrap();

        assert_eq!(assigned.name, "Alice_500");
        assert_eq!(assigned.next_suffix, Some(("alice".to_string(), 501)));
        assert_eq!(lookups.get(), 2, "the name, then the counted suffix");
    }
}
