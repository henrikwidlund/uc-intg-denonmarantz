# ADR 0016 — Answer an entity command at once

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, PR #17, commit `bd42ae6` |

## Context

`ucr-integration` runs the command handlers of all entities of a device in one command lane:
one command at a time per device. A receiver can take seconds to accept a command, for example
while it connects or while it is busy. HEOS commands go to another connection and must not wait
for the receiver. The Remote waits at most 10 seconds for the answer to a command.

## Decision

**A command handler parses the command, queues it to the device actor and answers at once**
(`src/driver/handlers.rs`). A command that the parse refuses gets its answer and is not queued:
an error, or OK when the user can send it again (ADR 0017). The device actor sends the command
and logs each error that comes after the answer.

**A single command has 9 seconds from the time it came** (`COMMAND_LIMIT` in
`src/device/mod.rs`). The wait for a connect and for the commands before it ends 1 second before
that. A send that still runs at the limit ends in the background and keeps the command lock, so
the next command still comes after it.

Alternatives considered:

- **The handler waits for the actor, with its own deadline.** It keeps error answers for
  failures at the receiver. Rejected: with one command lane per device, a slow receiver would
  hold the next press and the HEOS commands.

## Consequences

**Positive**

- A slow receiver never delays the answer to the next press, or a HEOS command. The next
  receiver command still waits for the slow one.
- A single command starts within 8 seconds or is not sent; a send that still runs at 9 seconds
  ends in the background.

**Negative / costs**

- The Remote never sees an error that happens at the receiver; it is only in the log.
- An activity on the Remote cannot see that a command failed.
