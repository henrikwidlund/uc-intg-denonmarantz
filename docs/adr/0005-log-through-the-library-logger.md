# ADR 0005 — Log through the library logger

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `driver-core`; commit `79bc8bf`, part "Use the logger of the library"; unfoldedcircle/integration-rust-sdk#185, #186 |

## Context

The driver had its own logger (commits `e17e59d`, `0f39fa5`) "with a debug log option in
settings.json" (commit `79bc8bf`).
`ucr-integration` (ADR 0003) has a logger that writes the records of `log` and `tracing`, a log
level page for its setup flow, and journal priorities. The driver logs with `log`; the
`denon-marantz` and `ucr-integration` libraries log with `tracing`.

## Decision

The driver uses the logger of `ucr-integration`. `main` starts it and names the driver targets:
the driver crate, `denon_marantz` (which also covers the other crates of the receiver library) and
`ucr_integration` (`src/main.rs:42-46`). The log level page of the library is in the advanced
setup (logging "The user picks the log level in the advanced setup"). `src/logging.rs` keeps only
the helpers that make texts from the Remote short and one line (see ADR 0006).

"The library logger does the same and more: a log level page in the advanced setup, debug for the
driver targets only, and priorities that keep debug lines in the log export of the Remote"
(commit `79bc8bf`).

A stored `debug_log` is not moved to a log level: the user chooses the level again. This matches
the Apple TV driver, which did the same.

Alternatives considered:

- **The own logger with `tracing-subscriber` and journald priorities.** Removed in the port: the
  library logger does the same and more.
- **A one-time move of `debug_log` to the new log level.** Dropped, to match the Apple TV
  driver.

## Consequences

**Positive**

- One log layout and one level page for the driver and the libraries.
- Debug lines stay in the log export of the Remote.

**Negative / costs**

- The log line layout changed for users; tools that read the log had to follow.
- A debug log that was on before the update must be chosen again.
- Gaps of the library logger are reported to the library (integration-rust-sdk#185, #186).
