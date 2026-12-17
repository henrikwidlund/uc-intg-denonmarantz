// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The lines of the driver log. Checks read the log only through [`LogText`]. Text in the middle
//! of a line never counts as a line start, a level or a target. A second line of a message counts
//! only if it starts like a log line.
//!
//! Line layout of the log output of `ucr-integration` for a file:
//! `<time> <LEVEL> <spans>: <target>: <message> <fields>`. Only a line with spans has the
//! `<spans>: ` part. The level name is padded to 5 characters on the left. The output has no ANSI
//! colors, as it is not a terminal. A message with a new line in it goes on over lines without
//! the start. All crates log through the same subscriber, so all lines have this layout.

use super::LogMark;

/// Target of the driver lines. The modules of the driver add `::<module>`.
const DRIVER_TARGET: &str = "uc_intg_denonmarantz";

/// Target of the library lines. The modules add `::<module>`, the other library crates
/// `_<name>`, for example `denon_marantz_heos`.
const LIBRARY_TARGET: &str = "denon_marantz";

/// Target of the messages that `ucr-integration` traces, see [`LogLine::is_traced_in`].
const TRACE_TARGET: &str = "ucr_integration::msg";

/// The level names of the driver log.
const LEVELS: [&str; 5] = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"];

/// One log line with a start.
#[derive(Clone, Copy, Debug)]
pub struct LogLine<'a> {
    /// The whole line, without the line end.
    pub line: &'a str,
    pub level: &'a str,
    pub target: &'a str,
    /// The message with its fields.
    pub message: &'a str,
    /// Position of the line in the log file.
    mark: LogMark,
}

impl LogLine<'_> {
    /// The position of the line in the log file. Exact only if the read bytes were UTF-8.
    pub const fn mark(&self) -> LogMark {
        self.mark
    }

    /// True for a line of the driver or one of its modules.
    pub fn is_driver(&self) -> bool {
        has_target(self.target, DRIVER_TARGET, &["::"])
    }

    /// True for a line of a library crate or one of its modules.
    pub fn is_library(&self) -> bool {
        has_target(self.target, LIBRARY_TARGET, &["::", "_"])
    }

    /// True for a traced message that the driver received with the JSON key and value `"msg"`
    /// and `msg`. `ucr-integration` writes it only with `UC_API_MSG_TRACING` set to `in` or
    /// `all` and the target at debug, see `Driver::command`. The line has the JSON text without
    /// spaces and the field `direction="in"`.
    pub fn is_traced_in(&self, msg: &str) -> bool {
        self.target == TRACE_TARGET
            && self.message.contains(" direction=\"in\"")
            && self.message.contains(&format!("\"msg\":\"{msg}\""))
    }

    /// True for a line at level WARN or ERROR.
    pub fn is_problem(&self) -> bool {
        matches!(self.level, "WARN" | "ERROR")
    }
}

/// True if `target` is `base` or `base` followed by one of `seps` and more.
fn has_target(target: &str, base: &str, seps: &[&str]) -> bool {
    target.strip_prefix(base).is_some_and(|rest| {
        rest.is_empty()
            || seps
                .iter()
                .any(|s| rest.len() > s.len() && rest.starts_with(s))
    })
}

/// The parts of `line`, which starts at `mark` in the log file. `None` for a line without
/// the `<time> <level> <target>:` start, for example the second line of a message or a panic.
fn parse_line(line: &str, mark: LogMark) -> Option<LogLine<'_>> {
    let (_time, rest) = line.split_once(' ')?;
    // The level name is padded, so more than one space can come before it.
    let (level, rest) = rest.trim_start_matches(' ').split_once(' ')?;
    if !LEVELS.contains(&level) {
        return None;
    }
    let (target, message) = split_target(after_spans(rest))?;
    Some(LogLine {
        line,
        level,
        target,
        message,
        mark,
    })
}

/// The target and the message of `<target>: <message>`. `None` if `text` does not start with a
/// target.
fn split_target(text: &str) -> Option<(&str, &str)> {
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .unwrap_or(text.len());
    let target = text[..end].strip_suffix(':')?;
    let message = match &text[end..] {
        "" => "",
        rest => rest.strip_prefix(' ')?,
    };
    (!target.is_empty() && !target.ends_with(':')).then_some((target, message))
}

/// `text` without the spans at its start: `<name>{<fields>}` or `<name>`, joined with `:`, then
/// `: `. Returns `text` if it starts with no spans. Spans without fields look like a target: they
/// count as spans only when a target with `::`, the driver target or the library target comes
/// after them.
fn after_spans(text: &str) -> &str {
    let mut rest = text;
    let mut fields = false;
    loop {
        let name = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if name == 0 {
            return text;
        }
        rest = &rest[name..];
        if rest.starts_with('{') {
            let Some(end) = fields_end(rest) else {
                return text;
            };
            rest = &rest[end..];
            fields = true;
        }
        let Some(next) = rest.strip_prefix(':') else {
            return text;
        };
        if let Some(after) = next.strip_prefix(' ') {
            let target = || {
                split_target(after).is_some_and(|(t, _)| {
                    t.contains("::") || t == DRIVER_TARGET || t == LIBRARY_TARGET
                })
            };
            return if fields || target() { after } else { text };
        }
        // `::` is part of a target.
        if next.starts_with(':') {
            return text;
        }
        rest = next;
    }
}

/// The length of the `{<fields>}` at the start of `text`. A `}` in a quoted value does not end
/// the fields.
fn fields_end(text: &str) -> Option<usize> {
    let (mut quoted, mut escaped) = (false, false);
    for (at, c) in text.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '}' if !quoted => return Some(at + 1),
            _ => {}
        }
    }
    None
}

/// A part of the driver log as read from the file, from `start` on. The lines borrow
/// from this text.
pub struct LogText {
    text: String,
    start: LogMark,
}

impl LogText {
    /// `text` read from `start` of the log file.
    pub(super) const fn new(text: String, start: LogMark) -> Self {
        Self { text, start }
    }

    /// `text` as if read from the start of the log file.
    #[cfg(test)]
    pub fn of(text: &str) -> Self {
        Self::new(text.to_owned(), LogMark::START)
    }

    /// `text` as if read from byte `start` of the log file.
    #[cfg(test)]
    pub fn at(start: u64, text: &str) -> Self {
        Self::new(text.to_owned(), LogMark::at(start))
    }

    /// The lines with a start, of all targets, in log order. A last line without a line end is
    /// included.
    pub fn entries(&self) -> impl Iterator<Item = LogLine<'_>> {
        let mut at = self.start.0;
        self.text.split_inclusive('\n').filter_map(move |raw| {
            let mark = LogMark(at);
            at += raw.len() as u64;
            let line = raw.strip_suffix('\n').unwrap_or(raw);
            parse_line(line.strip_suffix('\r').unwrap_or(line), mark)
        })
    }

    /// The lines of the driver itself.
    pub fn driver_lines(&self) -> impl Iterator<Item = LogLine<'_>> {
        self.entries().filter(LogLine::is_driver)
    }

    /// True if the message of a driver line contains `pattern`.
    pub fn driver_has(&self, pattern: &str) -> bool {
        self.driver_lines().any(|l| l.message.contains(pattern))
    }

    /// The number of driver lines whose message contains `pattern`.
    pub fn driver_count(&self, pattern: &str) -> usize {
        self.driver_lines()
            .filter(|l| l.message.contains(pattern))
            .count()
    }

    /// The whole text, also the lines without a start. Only for panics, which have no start.
    pub fn raw(&self) -> &str {
        &self.text
    }
}

/// A log line at `level` with `target` and `message`, with a line end.
#[cfg(test)]
pub fn test_line(level: &str, target: &str, message: &str) -> String {
    format!("2026-11-26T22:04:31.442817Z {level:>5} {target}: {message}\n")
}

/// The part of `src` before the first inline test module: a `#[cfg(test)]` line with a
/// `mod <name> {` line right after it, see [`is_inline_mod`]. The `#[cfg(test)]` line starts at
/// column 0 and the `mod` line has no comment after `{`. A `mod name;` file module does not
/// count. Source checks use it, so text that is only in test modules does not count.
#[cfg(test)]
pub fn code_part(src: &str) -> &str {
    const CFG_TEST: &str = "\n#[cfg(test)]\n";
    src.match_indices(CFG_TEST)
        .find(|&(at, _)| {
            src[at + CFG_TEST.len()..]
                .lines()
                .next()
                .is_some_and(is_inline_mod)
        })
        .map_or(src, |(at, _)| &src[..at])
}

/// Whether `line` starts an inline module: `mod name {` after optional spaces and an optional
/// `pub` or `pub(...)`.
#[cfg(test)]
fn is_inline_mod(line: &str) -> bool {
    let line = line.trim_start();
    let item = match line.strip_prefix("pub") {
        Some(rest) => match rest.strip_prefix('(') {
            Some(scope) => scope.split_once(')').map_or("", |(_, item)| item),
            None => rest,
        },
        None => line,
    };
    item.trim_start()
        .strip_prefix("mod ")
        .and_then(|rest| rest.strip_suffix('{'))
        .map(str::trim)
        .is_some_and(|name| {
            !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Option<LogLine<'_>> {
        parse_line(line, LogMark::START)
    }

    #[test]
    fn real_lines_are_parsed() {
        let lib = "2026-11-26T22:04:31.442817Z DEBUG avr{id=1 host=10.0.0.1}: \
                   denon_marantz::telnet: telnet connected host=10.0.0.1";
        let l = parse(lib).expect("a library line");
        assert_eq!(lib, l.line);
        assert_eq!(
            (
                "DEBUG",
                "denon_marantz::telnet",
                "telnet connected host=10.0.0.1"
            ),
            (l.level, l.target, l.message)
        );
        assert!(l.is_library() && !l.is_driver() && !l.is_problem());
        let deep = parse(
            "2026-11-26T22:04:31.442817Z  INFO avr{id=1 name=\"A: \\\"b}\"}:inner: \
             denon_marantz: deep",
        )
        .expect("a line with two spans");
        assert_eq!(
            ("INFO", "denon_marantz", "deep"),
            (deep.level, deep.target, deep.message)
        );
        let drv = parse(
            "2026-11-26T22:04:31.442817Z  INFO uc_intg_denonmarantz::device::actor: \
             [A] connected in 20 ms",
        )
        .expect("a driver line");
        assert_eq!(("INFO", "[A] connected in 20 ms"), (drv.level, drv.message));
        assert!(drv.is_driver() && !drv.is_library());
        let warn = parse("2026-11-26T22:04:31.442817Z  WARN uc_intg_denonmarantz: careful")
            .expect("WARN line");
        assert!(warn.is_problem());
        let error = parse("t ERROR uc_intg_denonmarantz: broken").expect("ERROR line");
        assert_eq!(("ERROR", "broken"), (error.level, error.message));
        assert!(error.is_problem());
        let other = parse("t  INFO tokio_tungstenite::x: shown").expect("another crate");
        assert!(!other.is_driver() && !other.is_library());
        let empty = parse("t  INFO uc_intg_denonmarantz:").expect("empty message");
        assert_eq!("", empty.message);
        // A span without fields comes before a target, not before a message.
        for (line, target, message) in [
            (
                "t DEBUG setup: uc_intg_denonmarantz::setup: scan",
                "uc_intg_denonmarantz::setup",
                "scan",
            ),
            (
                "t DEBUG a:b: uc_intg_denonmarantz: x",
                "uc_intg_denonmarantz",
                "x",
            ),
            ("t DEBUG a: denon_marantz: x", "denon_marantz", "x"),
            (
                "t  INFO conn{id=1}:setup: ucr_integration: x",
                "ucr_integration",
                "x",
            ),
            (
                "t  INFO uc_intg_denonmarantz: Listening on: 127.0.0.1:9090",
                "uc_intg_denonmarantz",
                "Listening on: 127.0.0.1:9090",
            ),
            (
                "t  INFO ucr_integration: note: x",
                "ucr_integration",
                "note: x",
            ),
        ] {
            let parsed = parse(line).expect(line);
            assert_eq!((target, message), (parsed.target, parsed.message), "{line}");
        }
    }

    #[test]
    fn lines_without_a_start_are_not_parsed() {
        assert!(
            parse("[A] connection closed").is_none(),
            "no level and target"
        );
        assert!(
            parse("t  NOTE uc_intg_denonmarantz: x").is_none(),
            "unknown level"
        );
        assert!(parse("t  INFO a b: x").is_none(), "no target");
        assert!(
            parse("t  INFO conn{id=1: ucr_integration: x").is_none(),
            "open fields"
        );
        assert!(parse("thread 'main' panicked at src/x.rs:1:2:").is_none());
        assert!(parse("").is_none());
        // The journal prefix is written only to the journal.
        assert!(parse("<4>uc_intg_denonmarantz: careful").is_none());
        // ANSI colors are written only to a terminal.
        assert!(
            parse("\u{1b}[2mt\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m uc_intg_denonmarantz: x").is_none()
        );
    }

    #[test]
    fn targets_need_a_separator_after_the_crate() {
        let target = |t: &str| {
            let line = format!("t  INFO {t}: x");
            let l = parse(&line).expect("a log line");
            (l.is_driver(), l.is_library())
        };
        assert_eq!((true, false), target("uc_intg_denonmarantz"));
        assert_eq!((true, false), target("uc_intg_denonmarantz::device::actor"));
        assert_eq!((false, false), target("uc_intg_denonmarantz_x"));
        assert_eq!((false, false), target("uc_intg_denonmarantzx::a"));
        assert_eq!((false, true), target("denon_marantz"));
        assert_eq!((false, true), target("denon_marantz::telnet"));
        assert_eq!((false, true), target("denon_marantz_heos::client"));
        assert_eq!((false, false), target("denon_marantzx"));
        assert_eq!((false, false), target("denon_marantz_"));
    }

    #[test]
    fn traced_messages_are_found_by_their_msg() {
        let line = "t DEBUG conn{id=1 peer=127.0.0.1:5}: ucr_integration::msg: \
                    {\"cat\":\"REMOTE\",\"kind\":\"event\",\"msg\":\"exit_standby\"} \
                    direction=\"in\"";
        let l = parse(line).expect("a traced line");
        assert!(l.is_traced_in("exit_standby"));
        assert!(!l.is_traced_in("enter_standby"));
        let out = line.replace("direction=\"in\"", "direction=\"out\"");
        assert!(
            !parse(&out).unwrap().is_traced_in("exit_standby"),
            "outgoing"
        );
        let other = line.replace("ucr_integration::msg", "ucr_integration::transport");
        assert!(
            !parse(&other).unwrap().is_traced_in("exit_standby"),
            "other target"
        );
    }

    #[test]
    fn text_in_a_message_is_not_a_line() {
        let log = LogText::of(
            "t DEBUG denon_marantz::avr: got t  WARN uc_intg_denonmarantz: [A] connect failed\n\
             trace t  INFO uc_intg_denonmarantz: [A] connected in 5 ms\n\
             t  INFO uc_intg_denonmarantz: [A] title: line one\n\
             line two t ERROR uc_intg_denonmarantz: x\n",
        );
        assert_eq!(2, log.entries().count());
        assert!(!log.driver_has("connect failed"), "library line");
        assert!(!log.driver_has("connected in"), "no start");
        assert!(!log.driver_has("line two"), "second line of a message");
        assert!(!log.driver_has("INFO"), "the start is not matched");
        assert!(log.driver_has("line one"));
        assert!(!log.entries().any(|l| l.is_problem()));
    }

    #[test]
    fn lines_have_their_position_in_the_file() {
        let first = test_line("INFO", "uc_intg_denonmarantz", "[A] a");
        let text = format!(
            "{first}second line of a message\r\n{}",
            "t DEBUG denon_marantz: b"
        );
        let log = LogText::at(100, &text);
        let lines: Vec<_> = log.entries().collect();
        assert_eq!(2, lines.len());
        assert_eq!(LogMark::at(100), lines[0].mark());
        let second = first.len() + "second line of a message\r\n".len();
        assert_eq!(LogMark::at(100 + second as u64), lines[1].mark());
        assert_eq!("b", lines[1].message, "a last line without a line end");
        assert_eq!(1, log.driver_count("[A] a"));
        assert_eq!(text, log.raw());
        let crlf = LogText::of("t  INFO uc_intg_denonmarantz: [A] x\r\n");
        assert_eq!(Some("[A] x"), crlf.entries().next().map(|l| l.message));
    }

    #[test]
    fn test_line_matches_the_driver_layout() {
        let line = test_line("WARN", "uc_intg_denonmarantz", "careful");
        // The layout of the log output of `ucr-integration` for a file.
        assert_eq!(
            "2026-11-26T22:04:31.442817Z  WARN uc_intg_denonmarantz: careful\n",
            line
        );
        let manifest = include_str!("../../../../Cargo.toml");
        let name = format!("\nname = \"{}\"\n", DRIVER_TARGET.replace('_', "-"));
        assert!(manifest.contains(&name), "driver crate name");
        let library = format!("\n{} = {{", LIBRARY_TARGET.replace('_', "-"));
        assert!(manifest.contains(&library), "library crate name");
    }

    #[test]
    fn code_part_ends_at_the_first_inline_test_module() {
        let code = "fn a() {}";
        for module in [
            "mod tests {",
            "mod page_tests {",
            "pub mod hooks {",
            "pub(super) mod hooks {",
            "pub(in crate::device) mod tests {",
            "    mod tests {",
            "    pub mod tests {",
        ] {
            let src = format!("{code}\n#[cfg(test)]\n{module}\n    fn t() {{}}\n}}\n");
            assert_eq!(code, code_part(&src), "{module}");
        }
        for before in [
            "fn a() {}\n#[cfg(test)]\nfn helper() {}",
            "fn a() {}\n#[cfg(test)]\nmod wait_limit_tests;\nfn b() {}",
        ] {
            let src = format!("{before}\n#[cfg(test)]\nmod tests {{\n}}\n");
            assert_eq!(before, code_part(&src), "{before:?}");
        }
        for src in [
            "fn a() {}\n#[cfg(test)]\nmod tests;\n",
            "fn a() {}\n#[cfg(test)]\npub(crate) mod tests;\n",
            "fn a() {}\n#[cfg(test)]\nmodule_tests {\n",
            "fn a() {}\n#[cfg(test)]\n",
            "x",
            "",
        ] {
            assert_eq!(src, code_part(src), "{src:?}");
        }
    }

    /// The driver and remote-sim use the same library rev, so the library texts that the checks
    /// read are the texts in the driver log.
    #[test]
    fn driver_and_sim_use_the_same_library_rev() {
        fn rev<'a>(manifest: &'a str, dep: &str) -> &'a str {
            let start = format!("{dep} = {{");
            let line = manifest
                .lines()
                .find(|l| l.starts_with(&start))
                .unwrap_or_else(|| panic!("no {dep} line"));
            line.split_once("rev = \"")
                .and_then(|(_, rest)| rest.split_once('"'))
                .map(|(rev, _)| rev)
                .unwrap_or_else(|| panic!("no rev in {line}"))
        }
        let library = LIBRARY_TARGET.replace('_', "-");
        let driver = rev(include_str!("../../../../Cargo.toml"), &library);
        let sim = include_str!("../../Cargo.toml");
        assert_eq!(driver, rev(sim, &library), "{library}");
        let heos = format!("{library}-heos");
        assert_eq!(driver, rev(sim, &heos), "{heos}");
    }
}
