# ADR 0019 — Show unavailable, not stale values

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, commit `7925099`, `src/driver/link.rs` (`connection`) |

## Context

When the driver loses the connection to a receiver, it does not know what changed on the
receiver since. The entities can keep their last values or show unavailable. When the Remote
enters standby, the driver disconnects on purpose, and the Remote wakes up again soon. Some
changes, for example a setup change, make the driver close a working connection and connect
again at once.

## Decision

**When the driver cannot know the state of the receiver, the entities show unavailable.** This
holds for a wanted connect that fails, for a connect with the stored values that finds another
receiver at the stored address, and while the receiver answers neither on telnet nor over HTTP.
A wrong value misleads the user. Showing no value is better than showing a wrong one.

**A disconnect that was asked for keeps the values.** At standby of the Remote, the link sends
`Disconnect`; the entities keep their states until the next connect, so the Remote shows them at
once after the wake-up.

**A connect again at once does not make the entities unavailable by itself** (`reconnect_now` in
`src/device/actor/connect.rs`, `7925099`). The causes are in receiver-connection, "Some changes
connect again at once". If the receiver answered right before, the entities keep their values
during this connect. After failed HTTP reads, they show unavailable already. If this connect
fails, the entities show unavailable.

The rule is in `connection` in `src/driver/link.rs`: `Disconnected` with the receiver wanted is
shown as unreachable; `Disconnected` without it keeps the states; `Connecting` keeps what the
Remote shows.

Alternatives considered:

- **Keep all values on every disconnect.** Rejected: after a lost connection the values can be
  wrong for a long time.
- **Clear the values at standby too.** Rejected: each wake-up would show unavailable entities
  until the connect ends.
- **Show unavailable while the driver connects again for a setup change or new receiver values.**
  Replaced in `7925099`: the receiver answered right before, so its values are not stale, and the
  entities showed unavailable for the time of each such connect. `7925099` is a port of Apple TV
  driver commit `ca0ed3f`, which gives this reason for the same rule after a network drop: a short
  drop made the entities unavailable for a few seconds, even when the next connect worked at once.

## Consequences

**Positive**

- The Remote shows no values that may be wrong, except after a standby and during a connect
  again at once.
- A wake-up shows the last values at once.

**Negative / costs**

- A value that changed during the standby shows until the receiver reports it (see ADR 0018).
- A network drop can make the entities unavailable until the reconnect. With telnet up, this
  happens only after telnet counts as lost (20 seconds) and an HTTP read fails.
- During a connect again at once, the entities can show values that changed on the receiver
  since its last answer, until this connect ends.
