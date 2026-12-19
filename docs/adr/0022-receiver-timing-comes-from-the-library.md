# ADR 0022 — Receiver timing comes from the library

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, ADR 0003, [ADR 0043](0043-the-reconnect-wait-comes-from-ucr-integration.md), [ADR 0044](0044-single-typed-queries-only-for-values-the-receiver-may-have.md) |

## Context

The `denon-marantz` library talks to the receiver. It paces telnet queries and HTTP requests,
reads the receiver after an HTTP command, and pauses its background reads after a command, so
that a receiver is not flooded. Each of these has a default in the library.

## Decision

**The driver uses the library defaults for receiver timing**: the delay of the read after a
command, the background pause, and the spacing of telnet and HTTP. Timing is not a setup
option. If a model needs other values, the library gets a new default.

Of the library timing settings, the driver sets only these: the connect timeouts, the connect retry,
the telnet keep-alive and the signal check time (`builder` in `src/device/discovery.rs`), and the
wait for the telnet answers of the start, 25 seconds (`TELNET_WAIT`). The driver has its own
timers only for what the library does not do: the tries of a connect (ADR 0023), the reconnect
wait (ADR 0043), the telnet tries after a start that could not open telnet, the HTTP reads
in HTTP mode and while telnet is down (also of the signal), and its own reads (ADR 0044).

Alternatives considered:

- **Timing options in the setup.** Rejected: users cannot know good values, and a fix for one
  model helps all users when it is a library default. This reason is reconstructed from the
  code and the commit history; it was not written down when the decision was made.

## Consequences

**Positive**

- One place to tune the timing for all models.

**Negative / costs**

- A model that needs other timing waits for a library release.
