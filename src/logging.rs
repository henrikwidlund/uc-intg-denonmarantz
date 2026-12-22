// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Texts from the Remote for log lines and error answers: short, and on one line.
//!
//! `ucr_integration::logging` writes the log. The driver logs with `log`, the `denon-marantz` and
//! `ucr-integration` libraries log with `tracing`.

use std::fmt;

/// Longest text from the Remote in a log line or in an error answer, in characters.
pub const REMOTE_TEXT_CHARS: usize = 100;
/// Longest error text in a log line or in an error answer, in characters before escaping. A
/// [`RemoteText`] with few escapes and a short text before it fits.
pub const ERROR_TEXT_CHARS: usize = 300;

/// The start of `text`: at most `max` characters.
pub fn cut(text: &str, max: usize) -> &str {
    text.char_indices()
        .nth(max)
        .map_or(text, |(end, _)| &text[..end])
}

/// Text from the Remote for a log line or an error answer. At most [`REMOTE_TEXT_CHARS`]
/// characters of it are written, in quotes. Control characters are escaped, so it stays on one
/// line. `"` and `\` are escaped too. An escape is longer than its character. `...` follows a
/// text that was cut.
pub struct RemoteText<'a>(pub &'a str);

impl fmt::Display for RemoteText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let start = cut(self.0, REMOTE_TEXT_CHARS);
        write!(f, "{start:?}")?;
        if start.len() < self.0.len() {
            f.write_str("...")?;
        }
        Ok(())
    }
}

/// An error text that can hold text from the Remote, for a log line or an error answer. At most
/// [`ERROR_TEXT_CHARS`] characters of it are written. Control characters and the line
/// separators U+2028 and U+2029 are escaped, so it stays on one line. An escape is longer than
/// its character. `...` follows a text that was cut. The full text is not built first.
///
/// The `Display` and the `Debug` of [`ServiceError`](crate::errors::ServiceError) write their
/// text through this type, so a log line needs no wrapper for it. Other error types need one,
/// and so do their `{:?}` texts.
pub struct RemoteError<'a, T>(pub &'a T);

impl<T: fmt::Display> fmt::Display for RemoteError<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut line = OneLine {
            out: f,
            left: ERROR_TEXT_CHARS,
            cut: false,
        };
        let result = fmt::Write::write_fmt(&mut line, format_args!("{}", self.0));
        // At the limit the writer returns `Err` to stop the text. This is not a failure.
        if line.cut { f.write_str("...") } else { result }
    }
}

/// The text of [`RemoteError`] for `text`. A text that needs no cut and no escape is returned as
/// it is, without a copy.
pub fn error_text(text: String) -> String {
    if text.chars().nth(ERROR_TEXT_CHARS).is_none() && !text.contains(breaks_line) {
        text
    } else {
        RemoteError(&text).to_string()
    }
}

/// True for a character that breaks a log line: a control character or a line or paragraph
/// separator (U+2028, U+2029). [`RemoteError`] escapes it.
pub const fn breaks_line(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// Writes at most `left` characters to `out` and escapes the characters that break a line, see
/// [`breaks_line`].
struct OneLine<'a, 'b> {
    out: &'a mut fmt::Formatter<'b>,
    left: usize,
    /// True if text was left out.
    cut: bool,
}

impl fmt::Write for OneLine<'_, '_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        // Start of the text that is not written yet.
        let mut plain = 0;
        for (at, c) in s.char_indices() {
            if self.left == 0 {
                self.cut = true;
                self.out.write_str(&s[plain..at])?;
                return Err(fmt::Error);
            }
            self.left -= 1;
            if breaks_line(c) {
                self.out.write_str(&s[plain..at])?;
                write!(self.out, "{}", c.escape_default())?;
                plain = at + c.len_utf8();
            }
        }
        self.out.write_str(&s[plain..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn remote_text_is_short_and_on_one_line() {
        assert_eq!(r#""get_x""#, RemoteText("get_x").to_string());
        assert_eq!(
            r#""a\nb\r\"c\"\u{1b}""#,
            RemoteText("a\nb\r\"c\"\u{1b}").to_string()
        );
        let limit = "x".repeat(REMOTE_TEXT_CHARS);
        assert_eq!(format!("\"{limit}\""), RemoteText(&limit).to_string());
        let long = "x".repeat(REMOTE_TEXT_CHARS + 1);
        assert_eq!(format!("\"{limit}\"..."), RemoteText(&long).to_string());
    }

    #[test]
    fn remote_error_is_short_and_on_one_line() {
        assert_eq!("", RemoteError(&"").to_string());
        assert_eq!("no `x`", RemoteError(&"no `x`").to_string());
        assert_eq!(
            "a\\nb\\r\\u{1b}\u{e5}",
            RemoteError(&"a\nb\r\u{1b}\u{e5}").to_string()
        );
        assert_eq!(
            "a\\u{2028}b\\u{2029}",
            RemoteError(&"a\u{2028}b\u{2029}").to_string()
        );
        // The text comes in parts.
        assert_eq!(
            "a\\nb c",
            RemoteError(&format_args!("{}{} {}", "a\n", "b", "c")).to_string()
        );
        let limit = "\u{e5}".repeat(ERROR_TEXT_CHARS);
        assert_eq!(limit, RemoteError(&limit).to_string());
        let long = "\u{e5}".repeat(ERROR_TEXT_CHARS + 1);
        assert_eq!(format!("{limit}..."), RemoteError(&long).to_string());
        // The limit can be in a later part.
        let parts = format_args!("{limit}{}", "\n");
        assert_eq!(format!("{limit}..."), RemoteError(&parts).to_string());
    }

    #[test]
    fn a_full_remote_text_in_an_error_keeps_its_closing_quote() {
        let long = "\u{e5}".repeat(REMOTE_TEXT_CHARS + 1);
        let error = format!("Not found: Unknown entity: {}", RemoteText(&long));
        let out = RemoteError(&error).to_string();
        assert_eq!(error, out);
        assert!(out.ends_with("\u{e5}\"..."), "{out}");
    }

    #[test]
    fn error_text_copies_only_a_text_that_changes() {
        // A text at the limit without a character to escape keeps its buffer.
        let clean = "\u{e5}".repeat(ERROR_TEXT_CHARS);
        let input = clean.clone();
        let buffer = input.as_ptr();
        let out = error_text(input);
        assert_eq!(clean, out);
        assert_eq!(buffer, out.as_ptr());
        assert_eq!("", error_text(String::new()));
        // A text that is too long, or with a character to escape, is written through
        // `RemoteError`.
        let long = "x".repeat(ERROR_TEXT_CHARS + 1);
        assert_eq!(RemoteError(&long).to_string(), error_text(long.clone()));
        assert!(error_text(long).ends_with("x..."));
        for (text, escaped) in [
            ("a\nb", "a\\nb"),
            ("a\u{7f}b", "a\\u{7f}b"),
            ("a\u{2028}b", "a\\u{2028}b"),
            ("a\u{2029}b", "a\\u{2029}b"),
        ] {
            assert_eq!(escaped, error_text(text.into()));
        }
    }

    #[test]
    fn cut_counts_characters() {
        assert_eq!("", cut("", 3));
        assert_eq!("ab", cut("ab", 3));
        assert_eq!("abc", cut("abcd", 3));
        // Each character has two bytes.
        assert_eq!("\u{e5}\u{e4}", cut("\u{e5}\u{e4}\u{f6}", 2));
        assert_eq!("", cut("abc", 0));
    }

    /// Text with control characters and line separators, up to `max` characters.
    fn any_text(max: usize) -> impl Strategy<Value = String> {
        let c = prop_oneof![
            4 => any::<char>(),
            1 => proptest::sample::select(&['\n', '\r', '\0', '\u{1b}', '\u{7f}', '\u{85}', '\u{2028}', '\u{2029}'][..]),
        ];
        proptest::collection::vec(c, 0..=max).prop_map(String::from_iter)
    }

    /// Writes each part with its own `write_str` call.
    struct Parts<'a>(&'a [String]);

    impl fmt::Display for Parts<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.iter().try_for_each(|part| f.write_str(part))
        }
    }

    proptest! {
        #[test]
        fn any_remote_text_is_short_and_on_one_line(text in any_text(2 * REMOTE_TEXT_CHARS)) {
            let out = RemoteText(&text).to_string();
            prop_assert!(!out.contains(breaks_line), "{out:?}");
            // An escaped character takes at most 10 characters.
            prop_assert!(out.chars().count() <= 2 + 10 * REMOTE_TEXT_CHARS + 3);
            let is_cut = text.chars().count() > REMOTE_TEXT_CHARS;
            let start: String = text.chars().take(REMOTE_TEXT_CHARS).collect();
            let dots = if is_cut { "..." } else { "" };
            // No character after the limit is written.
            prop_assert_eq!(&format!("{start:?}{dots}"), &out);
            // The text ends with the closing quote when it is not cut.
            prop_assert_eq!(is_cut, out.ends_with("\"..."));
        }

        #[test]
        fn a_short_clean_remote_text_is_only_put_in_quotes(text in "[a-zA-Z0-9 .:_\u{e5}-]{0,100}") {
            prop_assert_eq!(format!("\"{text}\""), RemoteText(&text).to_string());
        }

        #[test]
        fn any_remote_error_is_short_and_on_one_line(
            parts in proptest::collection::vec(any_text(ERROR_TEXT_CHARS / 2), 0..5),
        ) {
            let text = parts.concat();
            let out = RemoteError(&Parts(&parts)).to_string();
            prop_assert!(!out.contains(breaks_line), "{out:?}");
            // An escaped character takes at most 8 characters.
            prop_assert!(out.chars().count() <= 8 * ERROR_TEXT_CHARS + 3);
            let is_cut = text.chars().count() > ERROR_TEXT_CHARS;
            // The characters up to the limit, with escapes. No character after it is written.
            let mut expected = String::new();
            for c in text.chars().take(ERROR_TEXT_CHARS) {
                if breaks_line(c) {
                    expected.extend(c.escape_default());
                } else {
                    expected.push(c);
                }
            }
            if is_cut {
                expected.push_str("...");
            }
            prop_assert_eq!(&expected, &out);
            // One text gives the same output as its parts.
            prop_assert_eq!(&out, &RemoteError(&text).to_string());
            if !is_cut && !text.contains(breaks_line) {
                prop_assert_eq!(&text, &out);
            }
        }
    }
}
