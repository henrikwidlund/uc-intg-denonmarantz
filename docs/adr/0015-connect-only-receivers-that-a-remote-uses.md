# ADR 0015 — Connect only the receivers that a Remote uses

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, PR #17, commits `24f4c24`, `98947c6` |

## Context

A driver can have several receivers. The Python integration connects all of them. Each
connection holds a telnet link, a HEOS link and timers, and some old receivers allow only one
telnet connection. A Remote in standby shows nothing, so values that change during the standby
are read again at the wake-up anyway.

`ucr-integration` tells the driver for each device whether a Remote uses it (`Wanted`). What
"uses" means is in receiver-connection, "A receiver is connected while a Remote uses it".

## Decision

**A receiver is connected while a Remote uses it.** The link of each receiver
(`src/driver/link.rs`) sends `Connect` to the device actor when a Remote starts to use the
receiver, and `Disconnect` when no Remote uses it anymore.

**A command to a receiver that no Remote uses connects it.** This connection, with its
reconnects, stays until a Remote uses the receiver and then stops using it: the link sends
`Disconnect` only after it sent `Connect`. **There is no idle timer** that closes such a
connection. The driver runs on the Remote, and a Remote that sends commands to an entity has
normally subscribed it. The receiver is then in use, and its connection ends at the next standby
of that Remote.

The reason for connecting only used receivers is reconstructed from the code and the commit
history; it was not written down when the decision was made: fewer connections to the receivers,
and no telnet connection held to a receiver that allows only one.

Alternatives considered:

- **Connect all configured receivers**, as the Python integration does. Rejected: connections
  and reads for receivers that no awake Remote shows.
- **An idle timer for a connection that a command opened.** Rejected: on the Remote, the
  receiver that gets commands is normally in use, and its connection ends at the next standby;
  for a driver on a computer the case is not worth the code.

## Consequences

**Positive**

- No reads, polls or HEOS links for receivers that no awake Remote shows.
- The connection follows the standby of the Remote with no own timer.

**Negative / costs**

- The first command to an unused receiver waits for its connect.
- A driver on a computer keeps a connection that a command opened until a Remote uses the
  receiver and stops again.
