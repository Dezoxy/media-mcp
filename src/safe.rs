//! Only use these helpers for explicitly selected metadata fields, never for
//! free-form errors, filenames, account identifiers, or upstream log lines.
use serde_json::Value;
use std::net::Ipv4Addr;

/// Reject suspect display fields as a whole. Partial redaction of a path or
/// a URL can still reveal credentials or the layout of a private library.
pub fn label(value: &Value) -> Option<&str> {
    let raw = value.as_str()?;
    let text = raw.trim();
    if text.is_empty()
        || raw.len() > 256
        || raw.contains(['/', '\\', '@', '<', '>', '='])
        || raw.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        || text.to_ascii_lowercase().contains("bearer ")
        || text
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .any(|s| s.trim_matches('.').parse::<Ipv4Addr>().is_ok())
        || text.split_whitespace().any(sensitive_word)
    {
        return None;
    }
    Some(text)
}

fn sensitive_word(word: &str) -> bool {
    let word = word.trim_matches(['(', ')', ',', ';', '"', '\'']);
    // Treat IPv6-like runs conservatively, including bracketed addresses
    // and addresses next to a label or a port.
    word.contains("::")
        || word.matches(':').count() >= 3
        || (word.len() >= 28
            && word
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
}

pub fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

pub fn imdb_number(value: &Value) -> Option<u64> {
    let digits = value.as_str()?.strip_prefix("tt")?;
    if !(7..=10).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|n| *n > 0)
}

pub fn choice<'a>(value: &'a Value, allowed: &[&str]) -> Option<&'a str> {
    value.as_str().filter(|s| allowed.contains(s))
}

/// Keep only a plain UTC timestamp. Do not echo zone annotations or free text.
pub fn utc_date(value: &Value) -> Option<&str> {
    let raw = value.as_str()?;
    if raw.len() > 35
        || !raw.contains('T')
        || !(raw.ends_with('Z') || raw.ends_with("+00:00"))
        || !raw
            .bytes()
            .all(|c| c.is_ascii_digit() || b"-:T.Z+".contains(&c))
    {
        return None;
    }
    raw.parse::<jiff::Timestamp>().ok().map(|_| raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn imdb_numbers_only_accept_canonical_title_ids() {
        assert_eq!(imdb_number(&json!("tt0000520")), Some(520));
        for invalid in [
            "tt0000000",
            "tt1",
            "tt12345678901",
            "tt1234567?",
            "nm0000520",
            "1234567",
            "tt+1234567",
        ] {
            assert_eq!(imdb_number(&json!(invalid)), None);
        }
    }

    #[test]
    fn only_short_display_metadata_survives() {
        assert_eq!(label(&json!(" Árvíz – 2 ")), Some("Árvíz – 2"));
        for text in [
            "test@example.test",
            "host:192.0.2.3!",
            "host:[2001:db8::1].",
            "viewer (192.0.2.1)",
            "[2001:db8::1]:90",
            "host 192.0.2.2:3000",
            "file:///srv/private",
            "C:\\private",
            "a\nb",
            "a\u{202e}b",
            "Bearer value",
            "f".repeat(36).as_str(),
        ] {
            assert!(label(&json!(text)).is_none());
        }
        assert!(label(&json!({"private": "data"})).is_none());
        assert_eq!(number(&json!("24")), Some(24));
        assert_eq!(number(&json!(-1)), None);
        assert!(choice(&json!("unknown"), &["known"]).is_none());
    }
}
