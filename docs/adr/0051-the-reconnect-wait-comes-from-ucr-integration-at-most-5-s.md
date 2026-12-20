# ADR 0051 — The reconnect wait comes from ucr-integration, at most 5 s

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes ADR 0043                          |
| **Supersedes** | [ADR 0043](0043-the-reconnect-wait-comes-from-ucr-integration.md) |
| **Date**       | 2026-12-20                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `reconnect-max-5s`, [ADR 0003](0003-run-on-the-ucr-integration-library-and-use-it-first.md), [ADR 0015](0015-connect-only-receivers-that-a-remote-uses.md), [ADR 0050](0050-receiver-timing-comes-from-the-library-with-a-stable-telnet-time.md) |

## Context

After a failed connect, the device actor connects again after a wait, while the receiver is
wanted. The actor runs its own connects and reconnects (ADR 0015, ADR 0023), so it does not use
the connection supervisor of the library. It takes the wait from the `RetryPolicy` of
`ucr-integration` (ADR 0043). The longest wait of the library default is
30 seconds: a receiver that comes back, for example after a power cut, can stay unavailable on
the Remote for up to 30 seconds. The library lets a driver set the longest wait
(`RetryPolicy::with_backoff`). The Apple TV and Android TV drivers on the same library use
5 seconds.

## Decision

**The wait between connect tries is the `RetryPolicy` default of `ucr-integration` with a
longest wait of 5 seconds** (`retry_policy` and `reconnect_wait` in
`src/device/actor/connect.rs`): 0.5 seconds after the first failed try, twice as long after each
further one, at most 5 seconds, up to a fifth shorter at random. The wait counts from the start
of the failed try and ends at least 50 ms after its end. A connect request of a Remote, a
command that starts a connect, a connect again at once, and a connect that works start a new
count. The first wait, the growth, the jitter and the 50 ms floor stay the library's.

**It is a constant, not a setting.**

Alternatives considered:

- **Keep the library's 30 seconds.** Rejected: a receiver that is back stays unavailable too
  long.
- **Settings per receiver (first wait, longest wait, growth), as in the Android TV driver.**
  Rejected: more setup texts, stored fields and tests for a value that users do not need to
  change.
- **An own reconnect wait**: 2 seconds times the tries, at most 30 seconds. Replaced in
  `7925099` by the policy of `ucr-integration`, as the driver uses the library first (ADR 0003).

## Consequences

**Positive**

- A receiver that is back is found again within about 5 seconds of wait plus one try, while a
  Remote uses it.
- The driver has no retry math of its own: a fix of the policy in the library also fixes the
  driver.

**Negative / costs**

- While the receiver is off and a Remote uses it, the driver tries about every 5 seconds, each
  with one log line. The tries stop when the Remote goes to standby (ADR 0015).
- A change of the other defaults in the library changes the reconnect wait of the driver at the
  next library update.
- The telnet reconnect of the `denon-marantz` library has its own waits (ADR 0050); this ADR
  does not change them.
