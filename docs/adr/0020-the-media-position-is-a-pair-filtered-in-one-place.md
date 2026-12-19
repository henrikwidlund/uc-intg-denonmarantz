# ADR 0020 — The media position is a pair, filtered in one place

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-connection-and-state`, commits `0bab35e`, `e17ffc1`, `fb3b844`, `e61f109` |

## Context

The Remote shows the position of a media player that plays as `media_position` plus the time
since `media_position_updated_at`. HEOS reports the position every few seconds. In earlier
versions the progress bar jumped back after a wake-up (`fb3b844`), stood still or jumped back by
up to a second (`e17ffc1`), and many sends gave the Remote nothing new (`e61f109`).

## Decision

**The device actor sends the position for the time of the send**, in whole seconds rounded
down and never past the length, with the wall-clock moment at which HEOS was at that second
(`position_now` in `src/device/actor/heos_player.rs`). While HEOS is paused, the time is the
moment at which the actor took the HEOS position. All sends in the same second have the same
pair. The Remote then never gets an old position with a new time. The actor counts on from the
HEOS position that it took last. It takes a new one only for the first or a cleared position,
when the position moved by 2 seconds or more, when the play state or the length changed, or
after a step of the wall clock of more than 0.5 seconds.
This is the same model as in the Apple TV driver (github.com/henrikwidlund/uc-intg-appletv).

**One pre-filter in the link is the only place that compares sent pairs**
(`PositionFilter` in `src/driver/position.rs`). It drops a pair that shows the Remote nothing
new, restamps the last pair with the time of now when the state becomes `PLAYING` without a new
position, and sends the next pair after a wake-up or a new connection (`forget_pair`). The link
cache never stores the pair.

Alternatives considered:

- **Count the cached position on in the controller** when the cache is sent (`fb3b844`).
  Replaced when the driver moved to `ucr-integration` (PR #17): the library keeps the pair as
  the driver reports it, and at each wake-up of a connected receiver the link asks the actor
  for the position of now (`RefreshPosition`).
- **Send the HEOS position as reported.** Rejected: a wake-up jumped back to the position
  before the standby.
- **Send every pair.** Rejected: one send per second with no change (`e61f109`).

## Consequences

**Positive**

- The progress bar does not jump back after a wake-up and does not stand still.
- Pair rules can be tested in one module.

**Negative / costs**

- The actor keeps the wall-clock time of each HEOS position and must take the position again
  after a step of the wall clock of more than 0.5 seconds. It checks this only at a HEOS
  change, when the HEOS player becomes ready, and at a wake-up, so a send for another reason
  before that has a time from before the step.
