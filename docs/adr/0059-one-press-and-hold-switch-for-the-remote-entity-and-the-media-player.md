# ADR 0059 — One press-and-hold switch for the remote entity and the media player

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-22                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `media-player-press-and-hold`; [ADR 0027](0027-press-and-hold-is-off-by-default-with-a-measured-pace.md); [README.md](../../README.md) "Press-and-hold" |

## Context

The integration library has press-and-hold for the remote entity and, from Integration API
0.22, for the media player. The driver has it for the remote entity behind the environment
variable `UC_PRESS_AND_HOLD` (ADR 0027). The volume buttons of an activity usually go to the
media player, so a user with the variable set did not get the hold there.

## Decision

1. `UC_PRESS_AND_HOLD` turns press-and-hold on for the remote entity and the media player. The
   media player has no switch of its own.
2. A held media player command follows the rules of ADR 0027: the same commands repeat, at the
   same pace, and every other command is sent once at the hold.
3. The driver has one hold path. What a hold does depends on its action, not on the entity.

Alternatives considered:

- **A switch of its own for the media player.** Rejected: two settings for one behavior.
- **Always on for the media player.** Rejected: older Remote firmware sends a tap before the
  hold, so a held command that runs once would run twice.
- **Only the volume repeats on the media player.** Rejected: the two entities would differ for
  the same button.

## Consequences

**Positive**

- A held volume or cursor button works the same on both entities.
- The Apple TV driver uses the same switch for both entities.

**Negative / costs**

- With older Remote firmware and the variable set, a held media player command that runs once
  can run twice.
- With the variable set, the library answers a `stop_send` for the media player with OK when
  no button of the media player is held (without the variable: 501). The driver does not get
  it.
