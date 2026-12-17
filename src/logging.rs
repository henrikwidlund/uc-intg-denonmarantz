// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Logger with a debug log option.
//!
//! A user cannot set environment variables on the Remote, so the debug log is an option in
//! `settings.json`, read at the start. Where `RUST_LOG` can be set, for example on a computer, it
//! overrides the option.
//!
//! The libraries log with `tracing`. The driver and other crates log with `log`: [`LogTracer`]
//! forwards these records to the same subscriber.
//!
//! Line layout: `[<UTC time with ms> <LEVEL> <target>] <message> <fields> <spans>`, for example
//! `[2026-11-26T22:04:31.442Z DEBUG denon_marantz::telnet] telnet connected host=a avr{id=1 host=a}`.
//! The spans come after the message, so that a search for `] <message>` still finds the line.
//! On Linux, when stderr goes to the systemd journal, a priority prefix such as `<4>` comes first,
//! the time has no date and the line has no `<LEVEL>`: `<4>[22:04:31.442Z <target>] ...`. The
//! journal has the date and the level of each entry. Each line break or NUL in the message, fields
//! or spans becomes a space.

use jiff::Timestamp;
use std::fmt;
use std::sync::OnceLock;
use tracing::{Event, Level, Subscriber};
use tracing_log::{AsLog, LogTracer, NormalizeEvent};
use tracing_subscriber::filter::{EnvFilter, LevelFilter};
use tracing_subscriber::fmt::format::{DefaultFields, Writer};
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields, FormattedFields, MakeWriter};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::{LookupSpan, Registry};

/// Log filter without the debug log.
const DEFAULT_FILTER: &str = "info";
/// Log filter of the debug log. A name matches each module that starts with it, so
/// `denon_marantz` also covers the other library crates. They are listed so that they are easy
/// to see.
const DEBUG_FILTER: &str = "info,uc_intg_denonmarantz=debug,denon_marantz=debug,\
    denon_marantz_proto=debug,denon_marantz_discovery=debug,denon_marantz_heos=debug,\
    ucr_integration=debug";
/// Filter part for the messages that `ucr-integration` traces when `UC_API_MSG_TRACING` is `in`,
/// `out` or `all`.
const MSG_TRACING_FILTER: &str = "ucr_integration::msg=debug";
/// Which messages `ucr-integration` traces: `in`, `out` or `all`.
const ENV_API_MSG_TRACING: &str = "UC_API_MSG_TRACING";

/// `true` if `RUST_LOG` sets the log filter. Set by [`init`].
static RUST_LOG_SET: OnceLock<bool> = OnceLock::new();

/// Start the logger. Call it once, before anything is logged.
pub fn init(debug: bool) {
    let rust_log = std::env::var("RUST_LOG").ok();
    let msg_tracing = std::env::var(ENV_API_MSG_TRACING)
        .is_ok_and(|v| matches!(v.as_str(), "in" | "out" | "all"));
    let filter = rust_log
        .as_deref()
        .map_or_else(|| option_filter(debug, msg_tracing), env_filter_of);
    let subscriber = Registry::default()
        .with(filter)
        .with(fmt_layer(journal_stream(), std::io::stderr));
    if tracing::subscriber::set_global_default(subscriber).is_err() {
        return;
    }
    let _ = RUST_LOG_SET.set(rust_log.is_some());
    let _ = LogTracer::builder()
        .with_max_level(LevelFilter::current().as_log())
        .init();
}

/// Returns `true` if `RUST_LOG` sets the log filter.
pub fn rust_log_sets_filter() -> bool {
    RUST_LOG_SET.get().is_some_and(|&set| set)
}

/// The filter of the debug log option. With `msg_tracing`, the messages that `ucr-integration`
/// traces are logged too.
fn option_filter(debug: bool, msg_tracing: bool) -> EnvFilter {
    let filter = if debug { DEBUG_FILTER } else { DEFAULT_FILTER };
    let filter = EnvFilter::builder().with_regex(false).parse_lossy(filter);
    if msg_tracing {
        // A valid directive: the parse cannot fail.
        match MSG_TRACING_FILTER.parse() {
            Ok(directive) => filter.add_directive(directive),
            Err(_) => filter,
        }
    } else {
        filter
    }
}

/// The filter of `RUST_LOG`. Bad parts are left out, and each one gives a message on stderr.
/// Without a valid part only errors are logged.
fn env_filter_of(rust_log: &str) -> EnvFilter {
    EnvFilter::builder()
        .with_regex(false)
        .with_default_directive(LevelFilter::ERROR.into())
        .parse_lossy(rust_log)
}

/// Returns `true` if stderr goes to the systemd journal: `JOURNAL_STREAM` names the device and
/// inode of stderr. A child process can get the variable with another stderr.
#[cfg(target_os = "linux")]
fn journal_stream() -> bool {
    use std::os::fd::AsFd;
    use std::os::unix::fs::MetadataExt;

    let Some(value) = std::env::var_os("JOURNAL_STREAM") else {
        return false;
    };
    let Some(value) = value.to_str() else {
        return false;
    };
    let Ok(fd) = std::io::stderr().as_fd().try_clone_to_owned() else {
        return false;
    };
    std::fs::File::from(fd)
        .metadata()
        .is_ok_and(|meta| same_stream(value, meta.dev(), meta.ino()))
}

/// Returns `true` if `value` (`<dev>:<ino>` from `JOURNAL_STREAM`) names this device and inode.
#[cfg(any(target_os = "linux", test))]
fn same_stream(value: &str, dev: u64, ino: u64) -> bool {
    value.split_once(':').is_some_and(|(d, i)| {
        d.parse::<u64>().is_ok_and(|d| d == dev) && i.parse::<u64>().is_ok_and(|i| i == ino)
    })
}

/// Returns `true` if the output goes to the systemd journal.
#[cfg(not(target_os = "linux"))]
const fn journal_stream() -> bool {
    false
}

/// The fmt layer that writes lines with [`LineFormat`] to `writer`.
fn fmt_layer<S, W>(
    journal: bool,
    writer: W,
) -> tracing_subscriber::fmt::Layer<S, DefaultFields, LineFormat, W>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'w> MakeWriter<'w> + 'static,
{
    tracing_subscriber::fmt::layer()
        .event_format(LineFormat { journal })
        .with_writer(writer)
}

/// The sd-daemon priority prefix of a line for the journal. The log export of the Remote leaves
/// out the debug priority `<7>`, so info lines get the notice priority `<5>` and debug and trace
/// lines get the info priority `<6>`.
const fn priority_prefix(level: Level) -> &'static str {
    match level {
        Level::ERROR => "<3>",
        Level::WARN => "<4>",
        Level::INFO => "<5>",
        Level::DEBUG | Level::TRACE => "<6>",
    }
}

/// The level name, padded to 5 characters.
const fn level_name(level: Level) -> &'static str {
    match level {
        Level::ERROR => "ERROR",
        Level::WARN => "WARN ",
        Level::INFO => "INFO ",
        Level::DEBUG => "DEBUG",
        Level::TRACE => "TRACE",
    }
}

/// Shows the UTC time of day with milliseconds, for example `22:04:31.442Z`.
struct TimeOfDay(Timestamp);

impl fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const MS_PER_DAY: i64 = 86_400_000;
        let ms = self.0.as_millisecond().rem_euclid(MS_PER_DAY);
        let (seconds, ms) = (ms / 1000, ms % 1000);
        let (minutes, seconds) = (seconds / 60, seconds % 60);
        let (hours, minutes) = (minutes / 60, minutes % 60);
        write!(f, "{hours:02}:{minutes:02}:{seconds:02}.{ms:03}Z")
    }
}

/// Writes the lines in the layout of the module docs.
struct LineFormat {
    /// Write for the journal: a priority prefix first, the time without the date, no level name,
    /// and no line breaks in the body.
    journal: bool,
}

impl<S, N> FormatEvent<S, N> for LineFormat
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        // A record of the `log` crate has its real target in its fields.
        let normalized = event.normalized_metadata();
        let meta = normalized.as_ref().unwrap_or_else(|| event.metadata());
        let level = *meta.level();
        let now = Timestamp::now();
        let target = meta.target();
        if self.journal {
            // The priority prefix is the level of the entry.
            let prefix = priority_prefix(level);
            let time = TimeOfDay(now);
            write!(writer, "{prefix}[{time} {target}] ")?;
            // The journal makes a new entry for each line. `Writer::new` has the flags of this
            // layer: no ANSI colors, ANSI escapes in the message made safe.
            debug_assert!(!writer.has_ansi_escapes() && writer.sanitizes_ansi_escapes());
            let mut joined = JoinLines(writer.by_ref());
            write_body(ctx, Writer::new(&mut joined), event)?;
        } else {
            write!(writer, "[{now:.3} {} {target}] ", level_name(level))?;
            write_body(ctx, writer.by_ref(), event)?;
        }
        writeln!(writer)
    }
}

/// Write the message, the fields and the spans of `event`.
fn write_body<S, N>(
    ctx: &FmtContext<'_, S, N>,
    mut writer: Writer<'_>,
    event: &Event<'_>,
) -> fmt::Result
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    ctx.format_fields(writer.by_ref(), event)?;
    if let Some(scope) = ctx.event_scope() {
        let mut separator = ' ';
        for span in scope.from_root() {
            write!(writer, "{separator}{}", span.name())?;
            separator = ':';
            if let Some(fields) = span.extensions().get::<FormattedFields<N>>()
                && !fields.is_empty()
            {
                write!(writer, "{{{fields}}}")?;
            }
        }
    }
    Ok(())
}

/// Writes the text with a space for each line break (`\n` or `\r`) and each NUL. The journal
/// starts a new entry at each `\n` and NUL. A `\r` breaks the line in log viewers.
struct JoinLines<W>(W);

impl<W: fmt::Write> fmt::Write for JoinLines<W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut rest = s;
        // These bytes are ASCII, so `i` and `i + 1` are char boundaries.
        while let Some(i) = rest
            .bytes()
            .position(|b| matches!(b, b'\n' | b'\r' | b'\0'))
        {
            self.0.write_str(&rest[..i])?;
            self.0.write_char(' ')?;
            rest = &rest[i + 1..];
        }
        self.0.write_str(rest)
    }
}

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
/// The `Display` of [`ServiceError`](crate::errors::ServiceError) writes its text through this
/// type, so a log line needs no wrapper for it. Other error types and `{:?}` texts need one.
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
    use log::Log;
    use proptest::prelude::*;
    use std::io;
    use std::sync::{Arc, Mutex};

    /// Keeps the written lines.
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().expect("lock").extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Capture {
        fn lines(&self) -> Vec<String> {
            let bytes = self.0.lock().expect("lock").clone();
            String::from_utf8(bytes)
                .expect("UTF-8")
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    fn subscriber(
        filter: EnvFilter,
        journal: bool,
    ) -> (impl Subscriber + Send + Sync + 'static, Capture) {
        let capture = Capture::default();
        let writer = capture.clone();
        let subscriber = Registry::default()
            .with(filter)
            .with(fmt_layer(journal, move || writer.clone()));
        (subscriber, capture)
    }

    /// Splits a line into the time and the rest. Checks the time layout.
    fn split_time(line: &str) -> (&str, &str) {
        let rest = line.strip_prefix('[').expect("starts with [");
        let (time, rest) = rest.split_once(' ').expect("time");
        assert_eq!(24, time.len(), "{time}");
        assert!(time.ends_with('Z') && time.as_bytes()[19] == b'.', "{time}");
        assert!(time.parse::<Timestamp>().is_ok(), "{time}");
        (time, rest)
    }

    #[test]
    fn line_layout_for_remote_sim() {
        let (sub, capture) = subscriber(option_filter(true, false), false);
        tracing::subscriber::with_default(sub, || {
            tracing::info!(target: "uc_intg_denonmarantz::device::actor", "[A] connected in 20 ms");
            tracing::warn!(target: "uc_intg_denonmarantz", "careful");
            tracing::error!(target: "uc_intg_denonmarantz", "broken");
            tracing::debug!(target: "uc_intg_denonmarantz", "detail");
        });
        let lines = capture.lines();
        let rests: Vec<&str> = lines.iter().map(|l| split_time(l).1).collect();
        assert_eq!(
            vec![
                "INFO  uc_intg_denonmarantz::device::actor] [A] connected in 20 ms",
                "WARN  uc_intg_denonmarantz] careful",
                "ERROR uc_intg_denonmarantz] broken",
                "DEBUG uc_intg_denonmarantz] detail",
            ],
            rests
        );
        // The remote-sim tool reads the level from the second field.
        assert_eq!(Some("DEBUG"), lines[3].split(' ').nth(1));
    }

    /// Library `avr` spans have level error and target `denon_marantz`. Without the debug log, a
    /// library warning keeps its span. A filter for only one other library module drops the span.
    #[test]
    fn library_span_without_debug_log() {
        let emit = || {
            let span = tracing::error_span!(target: "denon_marantz", "avr", id = 1_u64);
            let _entered = span.enter();
            tracing::warn!(target: "denon_marantz::telnet", "skipped");
        };
        let rest = |filter| {
            let (sub, capture) = subscriber(filter, false);
            tracing::subscriber::with_default(sub, emit);
            capture
                .lines()
                .iter()
                .map(|l| l.rsplit_once("] ").expect("message").1.to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(vec!["skipped avr{id=1}"], rest(option_filter(false, false)));
        assert_eq!(
            vec!["skipped"],
            rest(env_filter_of("denon_marantz::telnet=debug"))
        );
        assert_eq!(
            vec!["skipped avr{id=1}"],
            rest(env_filter_of(
                "denon_marantz=info,denon_marantz::telnet=debug"
            ))
        );
    }

    #[test]
    fn span_context_follows_the_message() {
        let (sub, capture) = subscriber(option_filter(true, false), false);
        tracing::subscriber::with_default(sub, || {
            let host = "10.0.0.1";
            let id = 1_u64;
            let span = tracing::error_span!(target: "denon_marantz", "avr", id, host = %host);
            let _entered = span.enter();
            tracing::debug!(target: "denon_marantz::telnet", host = %host, "telnet connected");
            let inner = tracing::error_span!(target: "denon_marantz", "inner");
            inner.in_scope(|| tracing::info!(target: "denon_marantz", "deep"));
        });
        let lines = capture.lines();
        let rests: Vec<&str> = lines.iter().map(|l| split_time(l).1).collect();
        // No line for the span itself.
        assert_eq!(
            vec![
                "DEBUG denon_marantz::telnet] telnet connected host=10.0.0.1 \
                 avr{id=1 host=10.0.0.1}",
                "INFO  denon_marantz] deep avr{id=1 host=10.0.0.1}:inner",
            ],
            rests
        );
        assert!(lines[0].contains("] telnet connected"));
    }

    /// Log records keep their target. The debug option shows the debug lines of the driver and of
    /// the libraries in its filter, such as `ucr_integration::msg`, but not the debug lines of
    /// other crates. Message tracing adds only `ucr_integration::msg`.
    #[test]
    fn log_records_keep_their_target() {
        let emit = || {
            let tracer = LogTracer::new();
            for (level, target, text) in [
                (log::Level::Info, "other_crate::module", "other info"),
                (log::Level::Debug, "other_crate::module", "other detail"),
                (
                    log::Level::Debug,
                    "uc_intg_denonmarantz::driver",
                    "driver detail",
                ),
                (log::Level::Debug, "ucr_integration::msg", "message"),
            ] {
                tracer.log(
                    &log::Record::builder()
                        .level(level)
                        .target(target)
                        .module_path_static(Some(target))
                        .args(format_args!("{text}"))
                        .build(),
                );
            }
        };
        let (sub, normal) = subscriber(option_filter(false, false), false);
        tracing::subscriber::with_default(sub, emit);
        let (sub, debug) = subscriber(option_filter(true, false), false);
        tracing::subscriber::with_default(sub, emit);
        let (sub, traced) = subscriber(option_filter(false, true), false);
        tracing::subscriber::with_default(sub, emit);
        let rests = |c: &Capture| -> Vec<String> {
            c.lines()
                .iter()
                .map(|l| split_time(l).1.to_owned())
                .collect()
        };
        assert_eq!(
            vec!["INFO  other_crate::module] other info"],
            rests(&normal)
        );
        assert_eq!(
            vec![
                "INFO  other_crate::module] other info",
                "DEBUG uc_intg_denonmarantz::driver] driver detail",
                "DEBUG ucr_integration::msg] message",
            ],
            rests(&debug)
        );
        assert_eq!(
            vec![
                "INFO  other_crate::module] other info",
                "DEBUG ucr_integration::msg] message",
            ],
            rests(&traced)
        );
    }

    /// Splits a journal line without its priority prefix into the time of day and the rest.
    fn split_time_of_day(line: &str) -> (&str, &str) {
        let rest = line.strip_prefix('[').expect("starts with [");
        let (time, rest) = rest.split_once(' ').expect("time");
        let full = format!("2026-11-26T{time}");
        assert_eq!(24, full.len(), "{time}");
        assert!(time.ends_with('Z') && time.as_bytes()[8] == b'.', "{time}");
        assert!(full.parse::<Timestamp>().is_ok(), "{time}");
        (time, rest)
    }

    #[test]
    fn time_of_day_has_no_date() {
        for (full, short) in [
            ("2026-11-26T22:04:31.442Z", "22:04:31.442Z"),
            ("2026-11-26T00:00:00Z", "00:00:00.000Z"),
            ("2026-11-26T23:59:59.9999Z", "23:59:59.999Z"),
            ("1969-12-31T23:59:59.999Z", "23:59:59.999Z"),
        ] {
            let time: Timestamp = full.parse().expect("time");
            assert_eq!(short, TimeOfDay(time).to_string(), "{full}");
        }
    }

    #[test]
    fn journal_lines_have_a_prefix_a_short_time_and_no_level_name() {
        let (sub, capture) = subscriber(option_filter(true, false), true);
        tracing::subscriber::with_default(sub, || {
            tracing::warn!(target: "uc_intg_denonmarantz", "careful");
            tracing::debug!(target: "uc_intg_denonmarantz", "detail");
        });
        let lines = capture.lines();
        let line = lines[0].strip_prefix("<4>").expect("prefix");
        assert_eq!("uc_intg_denonmarantz] careful", split_time_of_day(line).1);
        let line = lines[1].strip_prefix("<6>").expect("prefix");
        assert_eq!("uc_intg_denonmarantz] detail", split_time_of_day(line).1);

        assert_eq!("<3>", priority_prefix(Level::ERROR));
        assert_eq!("<4>", priority_prefix(Level::WARN));
        assert_eq!("<5>", priority_prefix(Level::INFO));
        assert_eq!("<6>", priority_prefix(Level::DEBUG));
        assert_eq!("<6>", priority_prefix(Level::TRACE));
    }

    #[test]
    fn journal_lines_have_no_line_breaks() {
        let emit = || {
            let span = tracing::info_span!("session", note = %"a\nb");
            let _enter = span.enter();
            tracing::info!(target: "uc_intg_denonmarantz", text = %"c\r\nd", "one\ntwo\x1b");
        };
        let (sub, journal) = subscriber(option_filter(false, false), true);
        tracing::subscriber::with_default(sub, emit);
        let lines = journal.lines();
        assert_eq!(1, lines.len(), "{lines:?}");
        let line = lines[0].strip_prefix("<5>").expect("prefix");
        assert_eq!(
            "uc_intg_denonmarantz] one two\\x1b text=c  d session{note=a b}",
            split_time_of_day(line).1
        );

        let (sub, plain) = subscriber(option_filter(false, false), false);
        tracing::subscriber::with_default(sub, emit);
        assert_eq!(4, plain.lines().len());
    }

    #[test]
    fn join_lines_replaces_each_break() {
        use std::fmt::Write as _;
        let mut out = String::new();
        let mut joined = JoinLines(&mut out);
        for part in ["", "a\n", "\rb", "\n\n", "c", "ä\nö", "\0e"] {
            joined.write_str(part).expect("write");
        }
        assert_eq!("a  b  cä ö e", out);
    }

    #[test]
    fn journal_stream_must_match_stderr() {
        assert!(same_stream("2049:123456", 2049, 123_456));
        assert!(!same_stream("2049:123456", 2049, 123_457));
        assert!(!same_stream("2049:123456", 2048, 123_456));
        assert!(!same_stream("2049:abc", 2049, 0));
        assert!(!same_stream("", 0, 0));
        assert!(!same_stream("2049", 2049, 0));
        assert!(!same_stream("2049:123456:1", 2049, 123_456));
    }

    #[test]
    fn filters_select_the_lines() {
        let emit = || {
            tracing::debug!(target: "denon_marantz_heos::client", "heos detail");
            tracing::debug!(target: "other_crate", "other detail");
            tracing::info!(target: "other_crate", "other info");
        };
        let (sub, debug) = subscriber(option_filter(true, false), false);
        tracing::subscriber::with_default(sub, emit);
        let (sub, normal) = subscriber(option_filter(false, false), false);
        tracing::subscriber::with_default(sub, emit);
        let (sub, env) = subscriber(env_filter_of("other_crate=debug,bad=level"), false);
        tracing::subscriber::with_default(sub, emit);
        let (sub, empty) = subscriber(env_filter_of(""), false);
        tracing::subscriber::with_default(sub, || {
            emit();
            tracing::error!(target: "x", "failure");
        });
        let texts = |c: &Capture| -> Vec<String> {
            c.lines()
                .iter()
                .map(|l| l.rsplit_once("] ").expect("message").1.to_owned())
                .collect()
        };
        assert_eq!(vec!["heos detail", "other info"], texts(&debug));
        assert_eq!(vec!["other info"], texts(&normal));
        assert_eq!(vec!["other detail", "other info"], texts(&env));
        assert_eq!(vec!["failure"], texts(&empty));
    }

    /// The receiver library logs with `tracing`. The driver needs these lines in its log, with the
    /// span.
    #[tokio::test]
    async fn library_log_lines_reach_the_log() {
        // With only one dispatcher, `tracing` asks the dispatcher of the thread that first logs at
        // a callsite whether the callsite is on. A test thread without a dispatcher then turns the
        // callsite off for all threads. A second dispatcher that stays alive stops this.
        static SECOND: OnceLock<tracing::Dispatch> = OnceLock::new();
        SECOND.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new()));
        let (sub, capture) = subscriber(option_filter(true, false), false);
        let _guard = tracing::subscriber::set_default(sub);
        // Another test thread can register a callsite before this dispatcher exists and store it
        // as off after the rebuild of `set_default`. A second rebuild turns it on again.
        tracing::callsite::rebuild_interest_cache();
        // Nothing listens on this port, so the library logs that it got no answer. A fixed port
        // can be in use on a test machine.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("free port")
            .port();
        let result = denon_marantz::identify_on(
            "127.0.0.1",
            &[(denon_marantz::ReceiverType::AvrX, port)],
            denon_marantz::HttpConfig::default(),
        )
        .await;
        assert!(result.is_err());
        let lines = capture.lines();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("no answer when identifying")),
            "{lines:?}"
        );
        assert!(!lines.iter().any(|l| l.contains("avr;")), "{lines:?}");
    }

    /// `ucr-integration` logs with `tracing` on targets that start with `ucr_integration`, for
    /// example the command lane in `entity/worker.rs`. Its warnings reach the log with their
    /// fields. Its debug lines, such as a refused command, need the debug log.
    #[test]
    fn integration_library_lines_reach_the_log() {
        let emit = || {
            tracing::warn!(
                target: "ucr_integration::entity::worker",
                entity = "media_player.a",
                cmd_id = "on",
                "the command handler did not finish in time"
            );
            tracing::debug!(
                target: "ucr_integration::entity::worker",
                entity = "remote.a",
                cmd_id = "stop_send",
                "the command was refused"
            );
        };
        let warning = "WARN  ucr_integration::entity::worker] the command handler did not \
                       finish in time entity=\"media_player.a\" cmd_id=\"on\"";
        let refusal = "DEBUG ucr_integration::entity::worker] the command was refused \
                       entity=\"remote.a\" cmd_id=\"stop_send\"";
        for (debug, expected) in [(false, vec![warning]), (true, vec![warning, refusal])] {
            let (sub, capture) = subscriber(option_filter(debug, false), false);
            tracing::subscriber::with_default(sub, emit);
            let lines = capture.lines();
            let rests: Vec<&str> = lines.iter().map(|l| split_time(l).1).collect();
            assert_eq!(expected, rests, "debug log {debug}");
        }
    }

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
