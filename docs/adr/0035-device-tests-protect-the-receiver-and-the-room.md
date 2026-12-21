# ADR 0035 — Device tests protect the receiver and the room

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commits `48aefad`, `36731ec`, `4503fdb`; `tools/remote-sim/README.md` |

## Context

The device tests send commands that change the state of a real receiver in a real home: power,
source, sound mode, settings, volume and mute. A new source can be much louder at the same
volume. A test can stop in the middle, by a failure or a signal.

Reason: the maintainer set two limits on 2026-11-21: never put the volume above -40 dB, and never
select one named source of the home. Later questions and choices name what the rules guard against:
a new source "can add up to +12 dB unseen" (a question of 2026-11-30), "A source left changed is a
real problem" (a choice of 2026-11-28), and a setting whose set back fails can leave the IR remote
of the receiver locked, "bad for the owner" (a choice of 2026-11-28).

Reason (reconstructed), also: the rules protect the hearing of people in the room and the
speakers.

## Decision

Tests against a receiver follow these rules:

1. **Never set the volume above -40 dB**, and never raise it noticeably. A higher volume after a
   power on is lowered at once. A check that makes sound watches the volume about every second;
   a rise is set back and fails the check.
2. **Every source select goes through a mute guard**: mute, select, and read the input levels of
   the new source. When the levels fail, select the source from before while still muted. Unmute
   only while the volume is known, at or below -40 dB and at or below the volume at the start of
   the check. When this volume rule blocks the unmute, the receiver stays muted, the check selects
   no more sources, and the maintainer sets the source back.
3. **Set back what a check changed**, also after a failure, except the cases of rule 2. After a
   signal, the end steps set back the power and the mute state when the rules of the end steps allow
   it (no mute of the guard, second connection for power on) and, with the second connection, lower
   a volume that is above the start volume; other changes of the stopped check stay. Settings that
   the simple commands change and the source are saved to a restore file first, so the next run can
   set them back.
4. **Sources can be avoided** by name (`--avoid-sources` or a git-ignored file). Without names,
   the tool selects no source.

Alternatives considered:

- **Lower the volume by 12 dB before a source select, then read the levels.** Rejected for the
  mute guard of rule 2 (a choice of 2026-11-30).
- **Keep the check of the old source and read the levels of the new source after the switch.**
  Rejected for the mute guard of rule 2 (a choice of 2026-11-30).
- **Send settings that cannot be set back.** Rejected: such settings may stay changed after a run,
  so they are not sent (a choice of 2026-11-28).

## Consequences

**Positive**

- A test run keeps the volume at or below -40 dB; a rise is lowered within about a second and
  fails the check.
- The next run sets back the settings in the restore file of a stopped run (see
  `remote-simulator`, "The next run sets back the settings of a stopped run").

**Negative / costs**

- Many checks skip when a rule cannot be met, for example without the second connection or
  without avoided source names.
- The set back is not perfect; the README asks for a backup of the receiver settings first.
