# ADR 0021 — HEOS is a second link inside the device actor

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, PR #17, commits `a4bfbf5`, `853e836`, `600bd4b` |

## Context

Receivers with `CommApiVers` 0301 or higher have HEOS, a second protocol on TCP port 1255. HEOS
knows what network audio plays (title, artist, album, cover, position, length, repeat, shuffle)
and controls its playback. The telnet protocol of the receiver does not give the position, the
length, repeat or shuffle. HEOS has one volume for all zones of the receiver.

## Decision

**HEOS is a second connection of the device actor of the receiver, not a device or entity of
its own.** The `denon-marantz` library opens it with the start of the receiver connection and
the `Avr` owns it. The actor follows the HEOS player (`src/device/actor/heos_player.rs`), and the
media player shows what HEOS plays while HEOS is in use: the main zone is on and plays network
audio, and the HEOS player plays or is paused (or has an item while its play state is not
known).

The reason for one actor with two links, and for rejecting HEOS as its own device below, is
reconstructed from the code and the commit history; it was not written down when the decision
was made: it is one receiver with one set of entities, and the media player needs the receiver
state and the HEOS state together.

**While HEOS is in use, play and pause, stop, next, previous, repeat and shuffle go to
HEOS.** Volume and mute stay on the receiver: HEOS shares one volume for all zones.

**The HEOS reconnect and the count of a HEOS position to a given time live in the library**,
with the same waits as the driver had (`600bd4b`); the waits are in heos, "A failed HEOS connect
is tried again". No `CommApiVers` means no HEOS (`853e836`).

Alternatives considered:

- **HEOS as its own device or entity.** Rejected: two entities for one receiver and one zone.
- **Volume and mute over HEOS.** Rejected: HEOS would change the volume of all zones.

## Consequences

**Positive**

- One media player shows the receiver and HEOS together, and one connect and close covers both.
- Retry and position rules are shared with other users of the library.

**Negative / costs**

- The actor must keep the two links in sync: the first send waits for HEOS, and HEOS commands
  have their own order and time limit (5 seconds).
