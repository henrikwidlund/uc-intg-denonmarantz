# ADR 0007 — Unwind and restart a receiver after a panic

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `driver-core`; commit `a1108cd`; `src/panics.rs`; docs/ARCHITECTURE.md "Panics" |

## Context

"The release profile aborted at any panic, so one bug in a handler or in the task of one receiver
stopped the driver and all receivers. The library catches handler panics only when the build
unwinds." (commit `a1108cd`). Each receiver runs in its own actor and link task (ADR 0004), so a
bug in one of them need not stop the others. The device manager is shared by all receivers.

## Decision

The build unwinds at a panic: the release profile has no `panic = "abort"`.

- `ucr-integration` catches a panic in a command handler or a setup page and answers the Remote
  with an error.
- A panic in the actor or the link of a receiver ends both, and the device manager starts the
  receiver again with its configuration, at most 3 times in any 10 minutes (`RESTARTS`,
  `RESTART_WINDOW` in `src/panics.rs`).
- After the limit, the receiver stays unavailable until the driver restarts or a setup of it ends
  (panic-recovery "A saved setup or a restart starts an unavailable receiver again").
- A panic of the device manager while the driver runs aborts the process: all receivers need it,
  and the Remote starts the driver again.
- A panic in another task ends only that task, except in two library tasks (panic-recovery "A
  panic in another task ends only that task" and "Two library tasks pass a panic on").

The reason for the limit of 3 restarts in 10 minutes is reconstructed from the code and the
commit history; it was not written down when the decision was made: the numbers were taken over
from the Apple TV driver, a few restarts cover a rare bug, and a bug that comes back at each start
would otherwise restart the receiver in a loop and fill the log.

Alternatives considered:

- **`panic = "abort"` in the release profile.** Rejected: one bug stopped all receivers,
  and the library cannot catch a handler panic.
- **Unlimited restarts.** Rejected: a bug at each start would loop forever.
- **Restart the device manager too.** Rejected: all receivers need it, and the Remote starts
  the driver again after an abort.

The reason for rejecting a restart of the device manager is reconstructed from the code and the
commit history; it was not written down when the decision was made.

## Consequences

**Positive**

- A bug in the code for one receiver does not take down the others.
- A command or setup bug gives an error on the Remote and no stop.

**Negative / costs**

- A panic in a `Drop` while another panic unwinds still aborts the process, as Rust does.
- State that a panicking task held is lost; the new actor starts empty and connects again when a Remote uses the receiver.
