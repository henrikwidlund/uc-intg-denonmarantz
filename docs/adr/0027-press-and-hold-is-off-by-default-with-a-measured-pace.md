# ADR 0027 — Press-and-hold is off by default and repeats at a measured pace

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `entities`, commits `59cdc04`, `b9b1bc0`, `remote-ui#127`; [README.md](../../README.md) "Press-and-hold" |

## Context

The integration library can give a remote entity the press-and-hold feature (`stop_send`). The
library then gives the driver a held button as one hold and one release, and the driver repeats
the command until the release.

The Remote firmware sends a tap at the press of a physical button before the hold
(`remote-ui#127`). With press-and-hold on, a held button gives one extra step.

A receiver takes some time for each step. If the steps come faster than the receiver can run
them, it queues them, and the volume goes on after the release. At 50 ms per step this happens.

## Decision

1. Press-and-hold is behind the environment variable `UC_PRESS_AND_HOLD` (`1` or `true`), read
   once at the start. It is off by default.
2. Only volume up and down, the cursor keys and the 108 level steps of the command table (text
   ends with ` UP` or ` DOWN`, not a toggle) repeat. Every other command is sent once at the hold.
3. Each repeat starts 100 ms after the start of the send before it, 200 ms for the cursor keys,
   and only after that send has ended. The time is per receiver step, so a 1 dB volume command
   (two receiver steps) repeats every 200 ms. The first repeat has no extra delay.

The pace was measured on a receiver, not taken from another driver.

Alternatives considered:

- **On by default.** Rejected: the tap before the hold gives one extra step on every hold.
- **50 ms per step.** Rejected: the receiver queues the steps and goes on after the release.
- **300 ms per step, as the Apple TV driver uses.** Rejected: not measured on a receiver.
- **The Apple TV rules for a lost release and a wake-up during a hold.** Not needed: telnet has
  no held state on the receiver.

## Consequences

**Positive**

- A held volume or level button changes the value smoothly and stops at the release.
- Users who do not set the variable see no change.

**Negative / costs**

- While a hold repeats, the background reads of the receiver library wait for the commands, so
  the shown volume can be late (`press-and-hold` "Values follow a hold with a short delay").
- When too many commands wait for the receiver, the start of a hold can be refused
  (`press-and-hold` "A hold that is refused or fails does not repeat").
- The switch has to be turned on by hand until the Remote firmware stops sending the tap.
