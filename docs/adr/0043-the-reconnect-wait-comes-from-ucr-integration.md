# ADR 0043 — The reconnect wait comes from ucr-integration

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, commit `7925099`, [ADR 0003](0003-run-on-the-ucr-integration-library-and-use-it-first.md), [ADR 0022](0022-receiver-timing-comes-from-the-library.md) |

## Context

After a failed connect, the device actor connects again after a wait, while the receiver is
wanted. `ucr-integration` has a retry policy for the connects of a device (`RetryPolicy`). The
driver uses the library first (ADR 0003), but the device actor runs its own connects and
reconnects (ADR 0015, ADR 0023), so it does not use the connection supervisor of the library.

## Decision

**The wait between connect tries is the `RetryPolicy` default of `ucr-integration`**
(`reconnect_wait` in `src/device/actor/connect.rs`): 0.5 seconds after the first failed try,
twice as long after each further one, at most 30 seconds, up to a fifth shorter at random. The
wait counts from the start of the failed try and ends at least 50 ms after its end. A connect
request of a Remote, a command that starts a connect, a connect again at once, and a connect
that works start a new count.

Alternatives considered:

- **An own reconnect wait**: 2 seconds times the tries, at most 30 seconds, with the tries reset
  after 60 seconds of connection. Replaced in `7925099` by the policy of `ucr-integration`, as
  the driver uses the library first (ADR 0003).

## Consequences

**Positive**

- The driver has no retry math of its own: a fix of the policy in the library also fixes the
  driver.
- The first try after a failed connect comes after 0.5 seconds.

**Negative / costs**

- A change of the default in the library changes the reconnect wait of the driver at the next
  library update.
