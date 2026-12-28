//! Infer an outer sequence without consulting neighbouring catalog rows.
use regex::Regex;
use std::sync::LazyLock;

static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?ix)\.(?:part[0-9]+|r[0-9]+|par2|vol[0-9]+\+[0-9]+)",
        r"|(?:19|20)[0-9]{2}[-./]?[0-9]{2}[-./]?[0-9]{2}",
        r"|[0-9]{1,2}[-./][0-9]{1,2}[-./](?:19|20)[0-9]{2}",
        r"|[0-9]+\s*(?:/|of|x|×)\s*[0-9]+",
        r"|[0-9]+(?:[.,][0-9]+)?\s*(?:[kmgt]?i?b|bytes)(?:$|[^\pL\pN])",
        r"|(?:[0-9]{3,4}[pi]|[248]k)|yenc(?:\s+[0-9]+)?",
    ))
    .unwrap()
});
static LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[^\pL\pN])(?:set|series|pack|vol(?:ume)?|collection|gallery|batch|album|issue|book)[_\-#.:\s]*([0-9]+)(?:$|[^\pL\pN])"
    ).unwrap()
});

fn canonical(number: &str) -> String {
    let digits = number.trim_start_matches('0');
    format!("Set {}", if digits.is_empty() { "0" } else { digits })
}

fn positional(text: &str) -> Option<String> {
    let mut prefix = false;
    let mut outer = None;
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
    {
        if prefix && word.bytes().all(|b| b.is_ascii_digit()) {
            if let Some(first) = outer {
                return Some(canonical(first));
            }
            outer = Some(word);
        } else if word.chars().any(char::is_alphabetic) {
            prefix = true;
        }
    }
    None
}

pub fn set_number(subject: Option<&str>, filename: Option<&str>) -> Option<String> {
    let mut inferred = None;
    for text in [subject, filename].into_iter().flatten() {
        if !text.bytes().any(|b| b.is_ascii_digit()) {
            continue;
        }
        let clean = NOISE.replace_all(text, " ");
        if let Some(found) = LABEL.captures(&clean) {
            return Some(canonical(&found[1]));
        }
        inferred = inferred.or_else(|| positional(&clean));
    }
    inferred
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_before_positional() {
        for marker in [
            "vol.4",
            "set_04",
            "set 4",
            "SET-004",
            "series4",
            "pack#4",
            "volume:4",
            "collection.4",
            "gallery 4",
            "batch4",
            "album4",
            "issue4",
            "book4",
        ] {
            assert_eq!(
                set_number(Some(&format!("Trip 03 - 014 {marker}")), None).as_deref(),
                Some("Set 4"),
                "{marker}"
            );
        }
        assert_eq!(
            set_number(Some("Trip 03 - 014"), Some("vol.02.jpg")).as_deref(),
            Some("Set 2")
        );
    }

    #[test]
    fn only_an_outer_number_counts() {
        assert_eq!(
            set_number(Some("Trip 03 - 014.jpg"), None).as_deref(),
            Some("Set 3")
        );
        assert_eq!(
            set_number(None, Some("Name_02_007.jpg")).as_deref(),
            Some("Set 2")
        );
        for noise in [
            "[3/12]",
            "(1/25)",
            "3 of 12",
            "12.4 MB",
            "yEnc 12345",
            "2026-12-28",
            "12/25/2026",
            "20261228",
            "2026.12.28",
            "1920x1080",
            "1080p",
            "720p",
            "4K",
            ".part01",
            ".r00",
            ".par2",
            ".vol00+01",
        ] {
            assert_eq!(
                set_number(
                    Some(&format!("Trip {noise} beach_012.jpg")),
                    Some("beach_012.jpg")
                ),
                None,
                "{noise}"
            );
        }
        for name in ["beach_012.jpg", "IMG_1234.jpg", "sunset_04.jpg", ""] {
            assert_eq!(set_number(Some(name), Some(name)), None);
        }
    }
}
