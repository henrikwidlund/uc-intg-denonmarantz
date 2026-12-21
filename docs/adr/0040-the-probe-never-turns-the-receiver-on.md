# ADR 0040 — The probe never turns the receiver on

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `receiver-setup`; commit `a774a43`; [ADR 0013](0013-probe-over-the-telnet-connection-of-the-driver.md); [README "The probe"](../../README.md#the-probe) |

## Context

The probe checks which settings a receiver has (ADR 0013). It needs the main zone on: the
`denon-marantz` library refuses to probe while the main zone is off. A receiver is often in
standby when a user runs the setup, and when the driver connects.

## Decision

**The driver never sends a power command for a probe.** With the main zone off, the setup shows
the page "Turn on the receiver": the user turns the receiver on and chooses _Next_, or skips the
check. A skipped check stores the receiver without a probe. The device actor starts a probe by
itself only while the main zone is on.

Reason: a receiver in a home must not switch on, and change the sound in the room, without a
request of the user. The maintainer chose (2026-12-01) "Ask user, can skip", where the driver never
powers the receiver on by itself, over "Driver powers on", which is a write to the receiver and can
cause sound.

Alternatives considered:

- **Turn the receiver on for the probe and off again after it.** Rejected: the receiver and the
  room change without a request of the user.

## Consequences

**Positive**

- A setup or a connect never turns a receiver on without a request of the user.

**Negative / costs**

- The user must turn the receiver on by hand for the probe of the setup, or skip it.
- A receiver whose main zone is never on during a connection keeps an old or no probe result,
  and the entities, commands and buttons that follow from it.
