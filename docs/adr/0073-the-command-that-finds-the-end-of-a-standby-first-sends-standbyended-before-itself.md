# ADR 0073 — The command that finds the end of a standby first sends `StandbyEnded` before itself

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0071                  |
| **Supersedes** | [ADR 0071](0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md), only the cost "A run that woke the Remote and whose steps started before the actor got `StandbyEnded` ends after the steps it has sent." |
| **Date**       | 2026-12-28                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `the-wake-up-command-follows-the-standby-end`; [ADR 0003](0003-run-on-the-ucr-integration-library-and-use-it-first.md); [ADR 0016](0016-answer-a-command-at-once.md); [ADR 0037](0037-allocation-tests-guard-hot-paths.md); `src/driver/release_gate.rs` (`ReleaseGate`), `src/driver/handlers.rs` (`queue`), `src/driver/link.rs` (`release`, `wake`), `src/driver/entity_set.rs` (`Entities::gate`) |

## Context

A standby that ended before the link saw it sends one message `StandbyEnded` to the device
actor (ADR 0071). The actor then ends each remote run that has started to send, and the repeat
of a held button.

The press that woke the Remote is a command. Its command handler and the link run as two tasks,
and nothing orders their messages to the actor. `ucr-integration` handles `enter_standby`,
`exit_standby` and the command in order, so the release and the wake are known before the
handler runs. But the link often looks later than the handler. The library gives no order
between the messages that the link and a handler send to the actor (ADR 0071). It writes the
use of the receiver before it gives the command to the handler, and the gate reads that.

When the receiver is still connected, the run of the press starts at once. The `StandbyEnded`
of the link then comes after its first step and ends it: a sequence, a repeat or a held button
that wakes the Remote loses its steps after the first. ADR 0071 took this as a cost. A device
test with `tools/remote-sim` found it on its first run.

## Decision

**The first that finds the end of the standby, the link or a command handler, sends
`StandbyEnded`, and a handler sends it before its command.**

1. The link and the command handlers of a receiver share a release gate. The gate has its own
   count of the releases of the receiver (`Wanted::released`), apart from the counts of the
   link.
2. A command handler holds the gate while it queues its command. When the gate has a release
   and the receiver is wanted, the handler takes the release and queues `StandbyEnded` before
   the command.
3. The link sends `StandbyEnded` only when the gate still has the release, and while it holds
   the gate. So the actor gets one `StandbyEnded` for a standby with its end, and no command
   from after the wake comes before it.
4. A handler takes no release while the receiver is not wanted. The standby goes on, the link
   sends `Disconnect` for it from its own count, and a wake that follows still finds the
   release in the gate.
5. The link takes the releases of the gate as seen when it sends `Disconnect`, and at a wake
   while it has no open `Connect`, which is also its start. They are handled then, and give no
   `StandbyEnded` later.
6. The rest of ADR 0071 stays in force: what `StandbyEnded` ends and keeps in the actor, and
   that the link sends `RefreshPosition`, keeps its `Connect` open and sends `Disconnect` for
   the next standby.

Alternatives considered:

- **The actor holds each command back for a short time after a wake.** Rejected: a new time
  bound, and each press after a wake is late by it.
- **The actor does not end a run that is younger than a short time.** Rejected: a new bound,
  and the clock of the driver may not count the suspend (ADR 0071 rejected the same for a
  waiting command).
- **`ucr-integration` orders the release before the command.** Rejected for this change: the
  library tells the release through a value that the link waits on, and the command through a
  task of its own; the driver can order the two with what the library gives at `e04c7f8`.
- **The link sends `StandbyEnded` for every wake.** Rejected: the link is still later than the
  handler.
- **A standby number in the command and in `StandbyEnded`, so that the actor ends only older
  runs.** Rejected: the handler still needs the gate to know of a pending release, as the
  library does not give its counters, and the actor gets more code on the stop and hold paths
  for no gain.
- **The link forwards the commands, so that one task orders both.** Rejected: each command gets
  one more channel hop and waits while the link waits for the library, which slows a press and
  the pace of a hold.

## Consequences

**Positive**

- A sequence, a repeat or a held button that wakes the Remote is sent in full, also when the
  receiver is still connected.
- The device actor does not change: it gets the same messages, in an order that it handles.

**Negative / costs**

- Each command takes one lock that nothing else holds at that time and reads the use of the
  receiver once. It allocates nothing.
- A command from before the standby whose handler runs after the wake also gets `StandbyEnded`
  before it. It is then sent in full, as a command that waits is (ADR 0071, item 4).
- A handler can send `StandbyEnded` before the link has an open `Connect`, for example before
  the start of a new link. The actor then starts a connect, as for `Connect`, and the
  `Connect` of the link follows.
- The link and the handlers share one more value, and each new place of the link that sends
  `Connect`, `Disconnect` or `StandbyEnded` has to say what it does with the gate.
