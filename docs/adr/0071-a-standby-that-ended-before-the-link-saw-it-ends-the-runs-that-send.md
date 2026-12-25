# ADR 0071 — A standby that ended before the link saw it ends the runs that send and keeps the commands that wait

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-25                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `standby-with-wake-ends-runs`; [ADR 0003](0003-run-on-the-ucr-integration-library-and-use-it-first.md); [ADR 0015](0015-connect-only-receivers-that-a-remote-uses.md); [ADR 0027](0027-press-and-hold-is-off-by-default-with-a-measured-pace.md); [ADR 0035](0035-device-tests-protect-the-receiver-and-the-room.md); `src/driver/link.rs` (`release`, `wake`), `src/device/mod.rs` (`DeviceMsg::StandbyEnded`), `src/device/actor/command.rs` (`stop_sends`), `src/device/actor/connect.rs` (`standby_ended`) |

## Context

The link of a receiver sends `Connect` to the device actor when a Remote starts to use the
receiver, and `Disconnect` when no Remote uses it anymore (ADR 0015). A `Disconnect` ends the
remote runs and the repeat of a held button, and it stops each command that waits for the
connect.

The driver on the Remote is suspended together with the Remote. After the resume, the link can
find the standby and its end together. Two simple answers are both wrong:

- No message, or only `Connect`: a sequence, a repeat or a held button from before the standby
  goes on after the wake. For a held `volume_up`, the volume rises with nobody at the Remote.
- `Disconnect` and then `Connect`: the button press that woke the Remote reaches the actor in
  the same moment, and the `Disconnect` stops it. The user has to press again.

`ucr-integration` gives no order between a release and a command, so the driver cannot tell a
command from before the standby from the one that woke the Remote. The Apple TV driver solved
the same case with one message for a release with its wake.

## Decision

**A standby that ended before the link saw it ends what already sends and keeps what waits.**

1. The link counts each release of the receiver (`Wanted::released`), also when a Remote uses
   the receiver again. A release with its wake, after which the receiver is wanted, sends one
   message `StandbyEnded` to the actor, and no `Disconnect` and no `Connect`. The `Connect` of
   the link stays open, so the next standby sends `Disconnect`. A release from before the
   `Connect` of the link disconnects nothing.
2. At `StandbyEnded` the actor ends each remote run that has started to send, before its next
   step, and the repeat of a held button.
3. A hold whose first send has not ended at the `StandbyEnded` is kept with its repeat: it is
   sent and repeats until its release, as in the Apple TV driver. It can be the held button
   that woke the Remote. A hold from before the standby gets its release from
   `ucr-integration`, which ends each hold of a Remote when that Remote enters standby.
4. The actor keeps each single command and each remote run that waits for the connect or for
   the command before it, and sends it.
5. `StandbyEnded` closes nothing, stops no running connect and counts as no disconnect. The
   actor then does what `Connect` does.

Alternatives considered:

- **`Disconnect` and then `Connect`.** Rejected: it drops the press that woke the Remote.
- **Only `Connect`.** Rejected: a run or a held button from before the standby goes on.
- **Send a hold that waits once, with no repeat.** Rejected: the held button that woke the
  Remote would not repeat, and the user would have to hold it again. A hold from before the
  standby has an end without this rule: its release comes from `ucr-integration`.
- **Drop a waiting command that is older than a short time.** Rejected: a new bound, and the
  clock of the driver may not count the suspend.

## Consequences

**Positive**

- A sequence, a repeat or a held button does not go on after a standby, also when the driver
  was suspended with the Remote.
- The press that woke the Remote is sent, and the connection is not closed and opened again
  for it.

**Negative / costs**

- A hold from before the standby whose first send still waits at the `StandbyEnded` can
  repeat until its release reaches the actor. `ucr-integration` sends that release when the
  Remote enters standby.
- A command that waited from before the standby is sent after the wake, within its 9 seconds
  by the clock of the driver. A remote run that waits for the command before it has no
  deadline of its own; it starts when that command ends.
- A run that woke the Remote and whose steps started before the actor got `StandbyEnded` ends
  after the steps it has sent.
- The link and the actor have one more path for a standby. A second stop channel tells the
  runs that send from the ones that wait.
