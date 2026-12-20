# ADR 0050 — Receiver timing comes from the library, with a stable telnet time

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes ADR 0022                          |
| **Supersedes** | [ADR 0022](0022-receiver-timing-comes-from-the-library.md) |
| **Date**       | 2026-12-20                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `telnet-reconnect-wait`, ADR 0003, [ADR 0043](0043-the-reconnect-wait-comes-from-ucr-integration.md), [ADR 0044](0044-single-typed-queries-only-for-values-the-receiver-may-have.md) |

## Context

The `denon-marantz` library talks to the receiver. It paces telnet queries and HTTP requests,
reads the receiver after an HTTP command, and pauses its background reads after a command, so
that a receiver is not flooded. Each of these has a default in the library.

The library also opens a lost telnet connection again. After a network restart, a receiver
accepts and resets telnet connections for a few seconds. With the library default of
`TelnetConfig::stable_after` (zero), every connection counts as long enough, so such a receiver
gets new connections at the fastest pace of the library for as long as it does this. The rustdoc
of `TelnetConfig::stable_after` gives the rule.

ADR 0022 lists the library timing settings that the driver sets. This ADR adds one.

## Decision

**The driver uses the library defaults for receiver timing**: the delay of the read after a
command, the background pause, and the spacing of telnet and HTTP. Timing is not a setup
option. If a model needs other values, the library gets a new default.

Of the library timing settings, the driver sets only these: the connect timeouts, the connect retry,
the telnet keep-alive, the time a telnet connection must last to count as stable
(`stable_after`, the same 10 seconds as the keep-alive) and the signal check time (`builder` in
`src/device/discovery.rs`), and the wait for the telnet answers of the start, 25 seconds
(`TELNET_WAIT`). The driver has its own timers only for what the library does not do: the tries
of a connect (ADR 0023), the reconnect wait (ADR 0043), the telnet tries after a start that could
not open telnet, the HTTP reads in HTTP mode and while telnet is down (also of the signal), and its
own reads (ADR 0044).

`stable_after` is the keep-alive time because a connection that ends before one keep-alive time
has not shown that the link works. The rustdoc of `TelnetConfig::stable_after` in the library
says what such a connection does to the waits.

Alternatives considered:

- **Timing options in the setup.** Rejected: users cannot know good values, and a fix for one model
  helps all users when it is a library default (reconstructed; not written down at the time).
- **Keep the library default for `stable_after` (zero).** Rejected: a receiver that resets each
  connection for a long time gets new connections at the fastest pace of the library.

## Consequences

**Positive**

- One place to tune the timing for all models.
- A receiver that drops each telnet connection soon after it opens gets new tries at a slower
  pace.

**Negative / costs**

- A model that needs other timing waits for a library release.
- After a network restart of the receiver, telnet can come back later: the waits grow while the
  receiver resets connections. Until telnet is back, the driver reads the state over HTTP.
