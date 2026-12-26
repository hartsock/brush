//! Shared formatting for shell prompts, `HISTTIMEFORMAT` and saved shell state.

use jiff::fmt::strtime::{BrokenDownTime, Config, PosixCustom};

/// Match the fractional precision of existing UTC history entries and date formats.
fn precision(timestamp: jiff::Timestamp) -> usize {
    let nanos = timestamp.subsec_nanosecond().unsigned_abs();
    if nanos == 0 {
        0
    } else if nanos.is_multiple_of(1_000_000) {
        3
    } else if nanos.is_multiple_of(1_000) {
        6
    } else {
        9
    }
}

/// Jiff reads existing RFC 3339 strings directly, but its printer normally
/// removes every trailing zero, including those within a group of three.
#[cfg(feature = "serde")]
pub(crate) fn serialize_timestamp<'a, S: serde::Serializer>(
    value: impl Into<Option<&'a jiff::Timestamp>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value.into() {
        Some(ts) => {
            let digits = precision(*ts);
            serializer.serialize_some(&format!("{ts:.digits$}"))
        }
        None => serializer.serialize_none(),
    }
}

pub(crate) fn format(local: &jiff::Zoned, pattern: &str) -> String {
    // Use the old locale and fractional defaults, without interpreting a
    // literal such as `%%f` as a directive.
    let fraction = match precision(local.timestamp()) {
        0 => "",
        3 => "%.3f",
        6 => "%.6f",
        _ => "%.9f",
    };
    let mut adapted = String::with_capacity(pattern.len());
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            adapted.push(ch);
            continue;
        }
        match chars.next() {
            Some('f') => adapted.push_str("%9f"),
            Some('.') if chars.next_if_eq(&'f').is_some() => adapted.push_str(fraction),
            Some('+') => {
                adapted.push_str("%Y-%m-%dT%H:%M:%S");
                adapted.push_str(fraction);
                adapted.push_str("%:z");
            }
            Some(code) => adapted.extend(['%', code]),
            None => adapted.push('%'),
        }
    }
    BrokenDownTime::from(local)
        .to_string_with_config(
            &Config::new().custom(PosixCustom::new()).lenient(true),
            adapted,
        )
        .unwrap_or_else(|_| pattern.to_owned())
}

// Model: gpt-6.3-astra | Harness: Codex CLI | Operator: Shawn Hartsock | Time: 19:51 EST | Date: 2026-12-25
