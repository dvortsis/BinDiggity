//! Patterns of the `matches` predicate: `*` stands for any run of characters, `?` for one
//! character, and `\` makes the character after it literal. A pattern may match anywhere in the
//! text, and the case of the letters A to Z does not count.
//!
//! SQL evaluates patterns with `LIKE`. `Pattern::matches` gives the same answer for rows that
//! are not in SQLite.

use bindiggity_contracts::ContractError;

const MAX_PATTERN_BYTES: usize = 1024;
/// A pattern costs at most its length times the length of the text, for each run it looks for.
const MAX_ANY_RUNS: usize = 16;
/// All patterns of one search together, or of one stored rule.
pub(super) const MAX_PATTERNS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    Literal(char),
    AnyOne,
    AnyRun,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pattern(Vec<Piece>);

impl Pattern {
    pub(crate) fn parse(text: &str) -> Result<Self, ContractError> {
        let invalid = |message: &str| Err(ContractError::InvalidQuery(message.into()));
        if text.len() > MAX_PATTERN_BYTES {
            return invalid("a filter pattern can have at most 1,024 bytes");
        }
        // Free text on both sides, because a pattern may match anywhere.
        let mut pieces = vec![Piece::AnyRun];
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            let piece = match c {
                '*' => Piece::AnyRun,
                '?' => Piece::AnyOne,
                // A backslash at the end stands for itself.
                '\\' => Piece::Literal(chars.next().unwrap_or('\\')),
                c => Piece::Literal(c),
            };
            if piece != Piece::AnyRun || pieces.last() != Some(&Piece::AnyRun) {
                pieces.push(piece);
            }
        }
        if pieces.len() == 1 {
            return invalid("a filter pattern needs at least one character besides *");
        }
        if pieces.last() != Some(&Piece::AnyRun) {
            pieces.push(Piece::AnyRun);
        }
        if pieces.iter().filter(|p| **p == Piece::AnyRun).count() > MAX_ANY_RUNS + 2 {
            return invalid("a filter pattern can have at most 16 * characters");
        }
        Ok(Self(pieces))
    }

    /// The operand for `LIKE … ESCAPE '\'`.
    pub(super) fn like(&self) -> String {
        let mut out = String::new();
        for piece in &self.0 {
            match piece {
                Piece::AnyRun => out.push('%'),
                Piece::AnyOne => out.push('_'),
                Piece::Literal(c) => {
                    if matches!(c, '%' | '_' | '\\') {
                        out.push('\\');
                    }
                    out.push(*c);
                }
            }
        }
        out
    }

    pub(crate) fn matches(&self, text: &str) -> bool {
        let text: Vec<char> = text.chars().collect();
        let (mut at, mut piece) = (0, 0);
        // Where to go on when a later piece does not fit: the last run and the text it covers.
        let mut retry = None;
        loop {
            match self.0.get(piece) {
                Some(Piece::AnyRun) => {
                    piece += 1;
                    retry = Some((piece, at));
                    continue;
                }
                Some(Piece::AnyOne) if at < text.len() => {
                    (at, piece) = (at + 1, piece + 1);
                    continue;
                }
                Some(Piece::Literal(c))
                    if text.get(at).is_some_and(|t| t.eq_ignore_ascii_case(c)) =>
                {
                    (at, piece) = (at + 1, piece + 1);
                    continue;
                }
                None if at == text.len() => return true,
                _ => {}
            }
            match retry {
                Some((after, from)) if from < text.len() => {
                    retry = Some((after, from + 1));
                    (piece, at) = (after, from + 1);
                }
                _ => return false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use rusqlite::Connection;

    fn both(db: &Connection, pattern: &str, text: &str) -> bool {
        let pattern = Pattern::parse(pattern).unwrap();
        let sql: bool = db
            .query_row(
                r"SELECT ?1 LIKE ?2 ESCAPE '\'",
                [text, &pattern.like()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pattern.matches(text), sql, "{pattern:?} on {text:?}");
        sql
    }

    #[test]
    fn wildcards_escapes_and_letter_case() {
        let db = Connection::open_in_memory().unwrap();
        for (pattern, text, expected) in [
            ("beach", "At the BEACH.jpg", true),
            ("beach", "bea-ch", false),
            ("img*jpg", "IMG_0042.JPG", true),
            ("jpg*img", "IMG_0042.JPG", false),
            ("img_00?2", "img_0042", true),
            ("img_00?2", "img_002", false),
            ("100%", "100 files", false),
            ("100%", "100% done", true),
            ("a_b", "axb", false),
            (r"what\?", "what?", true),
            (r"what\?", "whats", false),
            (r"\*new\*", "a *new* one", true),
            (r"\*new\*", "a new one", false),
            (r"a\\b", r"a\b", true),
            (r"end\", r"the end\", true),
            ("sé?or", "un séñor", true),
        ] {
            assert_eq!(both(&db, pattern, text), expected, "{pattern} on {text}");
        }
    }

    #[test]
    fn costly_and_empty_patterns_are_refused() {
        assert!(Pattern::parse("").is_err());
        assert!(Pattern::parse("***").is_err());
        assert!(Pattern::parse(&"x".repeat(MAX_PATTERN_BYTES + 1)).is_err());
        assert!(Pattern::parse(&"*a".repeat(MAX_ANY_RUNS)).is_ok());
        assert!(Pattern::parse(&"a*".repeat(MAX_ANY_RUNS + 2)).is_err());
        // Repeated stars are one run.
        assert_eq!(
            Pattern::parse("a****b").unwrap(),
            Pattern::parse("a*b").unwrap()
        );
    }

    proptest! {
        #[test]
        fn agrees_with_sqlite(pattern in r"[abA%_*?\\é]{1,8}", text in r"[abB%_*?\\éÉ]{0,12}") {
            prop_assume!(Pattern::parse(&pattern).is_ok());
            both(&Connection::open_in_memory().unwrap(), &pattern, &text);
        }
    }
}
