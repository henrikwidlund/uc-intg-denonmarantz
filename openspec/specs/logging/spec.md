# logging Specification

## Purpose

Defines what the driver writes to its log, how a user picks the log level, and which data is kept
out of the log.

## Requirements

### Requirement: The user picks the log level in the advanced setup
The advanced setup SHALL offer a log level page with "Default (<level>)", where `<level>` is the
level that applies without a choice, the levels error, warn, info, debug and trace for the whole
log, and "Debug for this driver only" and "Trace for this driver only". A "for this driver only"
choice SHALL set the level of the driver, of the receiver library (`denon_marantz` and its other
crates) and of `ucr_integration`, and keep the level of the other targets. A choice SHALL take
effect at once.

#### Scenario: Debug for the driver only
- **WHEN** a user chooses "Debug for this driver only" on the log level page
- **THEN** debug lines of the driver, the receiver library and `ucr_integration` appear in the log at once, and other targets keep their level

### Requirement: A chosen log level survives a restart
A log level chosen in the setup SHALL be kept in `log_level.json` in the configuration folder and
used again after a restart. When the file cannot be written, the setup SHALL show an error, and the
choice SHALL apply until the driver stops. A `log_level.json` that cannot be read SHALL be ignored
with a warning. The log level SHALL NOT be part of the backup.

#### Scenario: Restart after a choice
- **WHEN** a user chooses "Debug for this driver only" and the driver restarts
- **THEN** the driver writes its debug lines from the start

### Requirement: A chosen log level is laid over the environment
A chosen level for the whole log SHALL replace the default level of `UC_LOG_LEVEL` and `RUST_LOG`. A level that
`RUST_LOG` sets for one target SHALL stay, unless a "for this driver only" choice sets that target.

#### Scenario: A target level in RUST_LOG
- **WHEN** the driver runs with `RUST_LOG=info,mdns_sd=debug` and a user chooses the level warn
- **THEN** the log has warnings and errors of the driver, and still has debug lines of `mdns_sd`

### Requirement: The default level comes from the environment
Without a chosen level, the driver SHALL take the level from `UC_LOG_LEVEL` (default info; a value
that is not a level gives info) and the levels of `RUST_LOG`; a level in `RUST_LOG` replaces the
one of `UC_LOG_LEVEL`. A `RUST_LOG` with a part that is not valid SHALL be ignored with a warning.

#### Scenario: A bad RUST_LOG
- **WHEN** the driver starts with `RUST_LOG=info,denon_marantz=loud`
- **THEN** `RUST_LOG` is ignored and the log has a warning

### Requirement: The debug log option of earlier versions is not used
A `debug_log` value in `settings.json` from an earlier version SHALL NOT change the log level. The
user SHALL choose the level again on the log level page.

#### Scenario: An old settings file
- **WHEN** the configuration folder holds a `settings.json` with `debug_log: true` and no `log_level.json`
- **THEN** the driver logs at the default level

### Requirement: Text from the Remote stays short and on one line
A value from the Remote in a log line or an error answer SHALL be written in quotes, with at most
100 characters, followed by `...` when it was cut. An error text SHALL have at most 300 characters,
followed by `...` when it was cut. Control characters and the line separators U+2028 and U+2029
SHALL be escaped, so that each log line and error answer stays on one line.

#### Scenario: A long command text with a line break
- **WHEN** a Remote sends a text of 500 characters with a line break that the driver cannot use
- **THEN** the log line and the error answer hold at most the first 100 characters of it, in quotes, with the line break escaped and `...` at the end

### Requirement: Backup data is never logged
The driver SHALL NOT write the data of a backup or a restore to the log, also not with message
tracing on.

#### Scenario: A backup with message tracing
- **WHEN** `UC_API_MSG_TRACING=all` is set, the log level is debug, and a user makes a backup
- **THEN** the log has no line with the receivers of the backup

### Requirement: Full receiver lines are logged only in test builds
The full telnet and HEOS lines, which can hold titles and account names, and the text of HEOS JSON
errors SHALL be logged only in a build with the `sensitive-logs` feature. A release SHALL NOT have
this feature. Values that the driver reads from the receiver MAY be logged in every build.

#### Scenario: A release build at trace level
- **WHEN** a build without `sensitive-logs` runs with `RUST_LOG=info,denon_marantz=trace`
- **THEN** the trace lines show the telnet commands but not the full lines that the receiver sends

### Requirement: Log lines have a fixed layout
Without `JOURNAL_STREAM`, each log line SHALL go to the standard output in the layout `<UTC time>
<level> <spans>: <target>: <message> <fields>`; a line without spans SHALL leave out `<spans>: `.

#### Scenario: Output to a file
- **WHEN** the driver runs without `JOURNAL_STREAM`, its output goes to a file, and it writes a warning
- **THEN** the line has the UTC time, then the level `WARN`, then the target and the message

### Requirement: Journal lines start with a priority
When `JOURNAL_STREAM` is set and not empty, each log line SHALL start with a systemd priority
prefix in place of the time and the level: error lines `<3>`, warnings `<4>`, info lines `<5>`
(notice), and debug and trace lines `<6>` (informational).

#### Scenario: Output to the journal
- **WHEN** the driver runs under systemd with `JOURNAL_STREAM` set and writes a warning
- **THEN** the line starts with `<4>` and has no time and no level name

### Requirement: A journal record stays on one line
When `JOURNAL_STREAM` is set and not empty, each CR, LF or NUL in a log record SHALL become a
space, so that each record is one line in the journal.

#### Scenario: A message with a line break in the journal
- **WHEN** the driver runs with `JOURNAL_STREAM` set and logs a message with a line break
- **THEN** the journal has one line for it, with a space in place of the line break

### Requirement: mDNS lines stay at info unless RUST_LOG names them
The log of the mDNS crate `mdns_sd` SHALL hold the lines at info or at the log level the user
picks, whichever is more severe, unless `RUST_LOG` has a level for `mdns_sd`.

#### Scenario: Debug log without an mDNS level
- **WHEN** the driver runs with `UC_LOG_LEVEL=debug` and without `RUST_LOG`
- **THEN** the log has no debug lines of `mdns_sd`

#### Scenario: Error log without an mDNS level
- **WHEN** the user picks the level error and `RUST_LOG` has no level for `mdns_sd`
- **THEN** the log has no info or warning lines of `mdns_sd`

### Requirement: Message tracing logs the messages of the Remote
With `UC_API_MSG_TRACING` set to `in`, `out` or `all`, the driver SHALL log the incoming, the
outgoing or all text messages of the Remote as debug lines with the target
`ucr_integration::msg`. The lines SHALL be written only when the log level has debug for that
target, for example with `RUST_LOG=info,ucr_integration::msg=debug`.

#### Scenario: Tracing at the default level
- **WHEN** the driver runs with `UC_API_MSG_TRACING=all` at the log level info
- **THEN** the log has no traced messages

### Requirement: Traced messages hold no secrets
In a traced message, tokens, passwords, PINs and other secret values, the values that a user
enters in the setup, and the text fields of setup pages SHALL be replaced by `***`.

#### Scenario: Tracing of a setup entry
- **WHEN** message tracing is on at debug level and a user enters an address on a setup page
- **THEN** the traced message has `***` in place of the address

### Requirement: The debug text of a command error is short and on one line
The debug text (`{:?}`) of a command error of the driver SHALL be the name of its kind, followed
by its text in parentheses when it has one. The text SHALL be cut and escaped like an error text
from the Remote, so a log line or a test message that holds it stays on one line.

#### Scenario: A long error text with a line break
- **WHEN** a command error with a text of 400 characters and a line break is written with `{:?}`
- **THEN** the result is one line: the name of the kind, then in parentheses the start of the text with the line break escaped and `...` at the end

#### Scenario: A kind without a text
- **WHEN** the error for a receiver that is not connected is written with `{:?}`
- **THEN** the result is `NotConnected`

### Requirement: WebSocket lines stay at info unless RUST_LOG names them
The log of the WebSocket crates `tungstenite` and `tokio_tungstenite` SHALL hold the lines at
info or at the log level the user picks, whichever is more severe, unless `RUST_LOG` has a level
for them. At trace, `tungstenite` logs each message in full, with secret values in clear text.

#### Scenario: Trace for the whole log
- **WHEN** the user picks the level trace for the whole log and `RUST_LOG` has no level for `tungstenite`
- **THEN** the log has no debug or trace lines of `tungstenite` or `tokio_tungstenite`

#### Scenario: RUST_LOG names the crate
- **WHEN** the driver runs with `RUST_LOG=info,tungstenite=trace`
- **THEN** the log has the trace lines of `tungstenite`
