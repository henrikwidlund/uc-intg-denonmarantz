# ADR 0072 — The close of a failed connect that is retried at once keeps what waits

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-28                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `waiting-runs-survive-a-connect-retry`; [ADR 0003](0003-run-on-the-ucr-integration-library-and-use-it-first.md); [ADR 0026](0026-remote-runs-end-at-the-next-command.md); [ADR 0071](0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md); `src/device/actor/mod.rs` (`CloseKind`), `src/device/actor/connect.rs` (`connect_failed`, `close_for`), `src/device/actor/command.rs` (`wait_for_run`, `HeldRepeat::ended`) |

## Context

A Remote that wakes asks for the receiver. When a connect of the driver runs at that time and
then fails, the driver starts the next connect at once, because a Remote wants the receiver now.

Each close of the actor ended every remote run and the repeat of every hold (ADR 0026: a
closed connection ends a run). The close of such a failed connect did that too. A sequence that
the user sent right after the wake was then not sent at all, and a held button was sent once and
did not repeat. The Remote had already got the answer OK for the sequence.

At this close no connection existed: a connect that fails has no connection. So a remote run
has sent no step, and it holds no receiver. The Apple TV driver has the same close, with a kind
for it.

## Decision

**The close of a failed connect that is retried at once ends what sends and keeps what has sent
nothing and still waits.**

1. A close has a kind (`CloseKind`). `ConnectRetry` is the close of a failed connect when the
   next connect starts at once, because a Remote asked for the receiver during the failed
   connect. Every other close is `Plain`.
2. The `ConnectRetry` close keeps a remote run that waits for the connect. The run waits for
   the next connect, until the deadline of its command.
3. The `ConnectRetry` close keeps a hold whose first send still waits (for the connect or for
   the command before it). The hold is sent on the next connection and repeats until its
   release.
4. The `ConnectRetry` close ends a repeat on the receiver of the failed connect. A hold whose
   first send went to that receiver starts no repeat.
5. A `Plain` close ends all remote runs and the repeat of each hold.
6. A new place that closes uses `CloseKind::Plain`. `ConnectRetry` is only for a failed connect
   whose next connect starts at once (item 1); it also needs that no connection exists and that
   the receiver is wanted.

ADR 0026 is followed and not changed: its rule is for a connection that is closed. At a
`ConnectRetry` close no connection existed, and the kept run has sent no step.

ADR 0071 is followed and not changed: this is the same rule (end what sends, keep what waits)
for one more event, with the same stop channel (`stop_sends`).

Alternatives considered:

- **A flag on the actor that the close reads.** Rejected: a flag that one caller sets for the
  next call is easy to leave set.
- **No stop at all at this close.** Rejected: a repeat on the receiver of the failed connect
  would then end only through the end of that receiver.

## Consequences

**Positive**

- A sequence or a held button from right after the wake of the Remote is not lost when one
  connect fails and the next one works.
- Every other close works as before.

**Negative / costs**

- A kept run is bounded by the deadline of its command: 9 seconds after the command came. It
  waits again at each further failed connect that is retried at once, until that deadline.
- A hold or a single command that has already asked the actor again (`send_again`) waits for
  one more connect only. If that connect fails too and is retried at once, the command is not
  sent, its answer is `Timeout`, and a hold does not repeat.
- A hold whose first send failed on the receiver of the failed connect, with nothing sent, and
  is then sent on the next connection does not repeat.
- Each place that closes has to choose a kind. A debug assert checks that `ConnectRetry` is
  used only without a connection and while the receiver is wanted.
