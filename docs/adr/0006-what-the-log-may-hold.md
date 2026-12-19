# ADR 0006 — What the log may hold

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `driver-core`; commits `7ff698c`, `a4bfbf5`; README "Backup and restore", "Development" |

## Context

Users attach the driver log to bug reports, and the Remote exports it. A debug log is only useful
when it shows what the receiver sent. Some receiver data is personal: the full telnet and HEOS
lines can hold titles and account names. Text from the Remote can be long and can hold line
breaks: "Text from the Remote reached log lines and error answers with no length limit and with
line breaks" (commit `7ff698c`). A backup holds the whole configuration.

## Decision

- Values that the driver reads from the receiver (telnet, HTTP, HEOS) may be logged when they
  come in.
- Text from the Remote and error texts are cut and escaped, so each line stays one line
  (logging "Text from the Remote stays short and on one line"; `src/logging.rs`).
- Backup data is never logged.
- The full telnet and HEOS lines and the text of HEOS JSON errors are logged only with the cargo
  feature `sensitive-logs`: "They can hold titles and account names: only for tests, never in a
  release" (`Cargo.toml`).

Alternatives considered:

- **No values in the log at all.** Rejected for receiver data: the values are needed to debug
  how a receiver behaves.
- **No limit on text from the Remote.** Rejected: a long text or a line break can make a log line
  unreadable or look like a second line.

## Consequences

**Positive**

- A debug log of a release build shows what the receiver reported.
- Titles and account names do not reach a log of a release build.

**Negative / costs**

- A problem with the raw lines needs a test build with `sensitive-logs`.
- Every new log line with text from the Remote must go through the helpers of `src/logging.rs`.
