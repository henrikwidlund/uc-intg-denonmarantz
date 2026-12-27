# Design

## Context

Current State Analysis, measured at commit `b721369` (`main`). See proposal.md, Why, for the
motivation.

The link (`src/driver/link.rs`):

- `run` (`:178`) keeps two clones of `Wanted`, one for each wait (`:180`-`:181`). `asked`
  (`:185`) says that the link sent `Connect` and no `Disconnect` after it.
- The wake branch (`:211`) calls `wake` (`:230`), which sends `Connect` when the receiver is
  wanted and `RefreshPosition` when the actor is connected.
- The release branch (`:215`) waits with `unwanted.wait_for(false)`. It waits for the value. A
  standby whose end came before the link looks has the value `true` again, so the branch does
  not run and no `Disconnect` is sent. The wake branch then sends `Connect`.
- `ucr-integration` at the pinned revision `ae9b67e` has `Wanted::released`, which counts each
  release, also when the receiver is wanted again. The Apple TV driver pins the same revision
  and uses it.

The actor (`src/device/actor/`):

- `mod.rs:594`-`:595`: `Connect` runs `start_connect_for_remote` (`connect.rs:425`), `Disconnect`
  runs `disconnect` (`connect.rs:923`).
- `disconnect` raises `disconnects` (`connect.rs:924`) and calls `stop_runs` (`:927`). A single
  command that came during a connect is not sent after it when the connection was closed or
  opened again (`stale`, `command.rs:612`): test
  `a_command_that_waits_for_a_connect_is_not_sent_after_a_standby_and_a_wake_up`
  (`command_tests.rs:2444`).
- `stop_runs` (`command.rs:648`) gives `run_stop` (`mod.rs:372`) a new value. One channel for
  all: a remote run subscribes when its command comes (`command.rs:134`) and uses that receiver
  for its wait for the connect and for its steps (`:182`); the repeat of a hold subscribes when
  its command comes (`held_repeat`, `command.rs:663`), and `spawn_repeat` (`:676`) starts no
  repeat when the receiver has a new value.
- The steps of a run start in a callback of the actor, after the wait for the connect
  (`command.rs:150`). An entry that a handler starts is polled two passes later
  (`ctx.rs:21`), so a command and a link message of one mailbox batch are both handled before
  the wait of the command is first polled.
- The library ends each hold of a Remote at its `enter_standby`, at its `disconnect` event and
  when its WebSocket connection closes (`end_holds_of` in
  `crates/ucr-integration/src/engine/core.rs`, revision `ae9b67e`). It sends the release to the
  driver, on the path of the commands, in no fixed order with the messages of the link. The
  actor handles a release before the checks of the queue and the deadline (`command.rs:778`),
  so a release is never dropped.

Docs: `docs/ARCHITECTURE.md:311`-`:313` (a `Disconnect` ends a run) and `:349`-`:352`
(`stop_runs` ends the runs and the repeat at a `Disconnect`, also at standby).

## Goals / Non-Goals

**Goals:**

- A remote run that sends and the repeat of a held button from before a standby end, also when
  the link finds the standby together with its end.
- The press that woke the Remote is sent: a single command or a remote run that waits is kept.
- A held button that woke the Remote is sent and repeats until its release.

**Non-Goals:**

- A standby that the link sees before its end. It keeps `Disconnect`, then `Connect`.
- An order between a release and a command. The library gives none.
- A close and a new connect after a suspend.
- An own end for a hold from before the standby whose first send still waits. The release of
  the library ends it (Decision 3).

## Decisions

1. **The link waits for a release, and a release with its wake is one message.** The release
   branch waits with `Wanted::released` and comes before the wake branch in the `biased`
   select. `release` takes the wake first (`woken.woken().now_or_never()`), then the releases
   so far as seen, then reads the value. With a wake and a wanted receiver it forgets the
   position pair, sends `DeviceMsg::StandbyEnded`, sends `RefreshPosition` when the actor is
   connected (the parts of `wake` that are not the `Connect`), logs
   `[<key>] standby ended before it was seen, ending the runs that send` at debug level and
   returns `true`: the `Connect` of the link stays open, so the next standby sends `Disconnect`.
   Otherwise it sends `Disconnect` and returns `false`. `wake` takes the releases so far as
   seen when the link has no open `Connect`: they came before this `Connect`. This is the link
   of the Apple TV driver. Alternatives: (a) `Disconnect` and then `Connect`; not taken: the
   `Disconnect` drops the press that woke the Remote. (b) Only `Connect`; not taken: a run or a
   held button from before the standby goes on, which is the bug. (c) A flag on `Disconnect`;
   not taken: the two paths share almost nothing (no `want = false`, no count, no wait, no
   close).
2. **A second stop channel tells the runs that send from the ones that wait.** The actor gets
   `send_stop` next to `run_stop`. `stop_runs` gives both a new value. `stop_sends`, which only
   `StandbyEnded` calls, gives only `send_stop` a new value. A remote run keeps its `run_stop`
   receiver for its wait for the connect, for the check at the first poll of its steps and
   for the wait of its first step for the command lock. `commands::run_steps` gets that
   receiver and the sender of `send_stop`. When the first step has the lock, it subscribes to
   `send_stop` and then checks the `run_stop` receiver once more; the later steps watch only
   `send_stop`. A `stop_runs` gives both channels a new value, so it is seen in one of them
   and there is no gap. So every stop of today ends a run as before, and `StandbyEnded` ends
   only a run whose first step took the command lock. A run that waits for the connect or for
   the command before it is kept, as in the Apple TV driver. Alternative: the two counts in
   one channel of the Apple TV driver (`Stops { all, sends }`). Not taken: the runs here wait
   for a change and compare no count, so a second channel of the same kind is the smaller
   form.
3. **The repeat of a hold watches `send_stop` from its start.** `held_repeat` subscribes to
   `run_stop` when the command of the hold comes. `spawn_repeat`, which runs when the first
   send has ended, starts no repeat when that receiver has a new value (a release, a new
   command, a `Disconnect` or a close came), and else subscribes to `send_stop` in the same
   pass of the actor. A repeat that runs ends at `StandbyEnded`. A hold whose first send has
   not ended at `StandbyEnded` is kept with its repeat: it is sent and repeats until its
   release. This is the rule of the Apple TV driver, by decision of the owner. Reason: the
   driver cannot tell a hold from before the standby from the hold that woke the Remote,
   because the library gives no order between a release and a command, and the held button
   that woke the Remote must repeat. A hold from before the standby cannot repeat without an
   end: the library sends its release at `enter_standby` (see Context), and that release
   either stops the repeat before it starts (the `run_stop` check) or ends it. Cost: such a
   hold can repeat until its release reaches the actor. Alternative: a hold that waits is sent
   once with no repeat (`held_repeat` subscribes to `send_stop`). Not taken: a held button
   that wakes the Remote would be sent once, and the user would have to hold it again.
4. **`StandbyEnded` counts as no disconnect and closes nothing.** `standby_ended` logs
   `[<name>] standby ended before it was seen, the runs that send end` at debug level, calls
   `stop_sends` and then `start_connect_for_remote`, as `Connect` does. It does not raise
   `disconnects`, does not clear `want` and cancels no connect or reconnect timer. A single
   command is never ended by a stop channel, so it is kept. In the wait of an earlier
   `Disconnect`, `start_connect` keeps the connection (`want_again`), as for a `Connect`.
5. **Commands that wait from before the standby are sent too.** They cannot be told from the
   press that woke the Remote. The window is small: a command waits only for a connect or for
   the command before it, and at most 9 seconds by the clock of the driver. A remote run that
   waits for the command before it has no deadline of its own; it starts when that command ends.
6. **[ADR 0071](../../../docs/adr/0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md)
   records decisions 1 to 5.**

Bounds: none new. No queue, timeout, retry or poll interval is added or changed. The 2 s wait
of a `Disconnect` does not apply to `StandbyEnded`.

## Risks / Trade-offs

Failure Mode Analysis (standby of the Remote, receiver commands that change device state, the
volume, the connection to the receiver):

- [A held `volume_up` from before the standby repeats after the wake] → `send_stop` ends a
  repeat that runs; test `a_standby_end_ends_the_repeat_of_a_held_button`. A hold whose first
  send still waits keeps its repeat, and the release of the library ends it: a release
  before the first send has ended starts no repeat; tests
  `a_hold_that_waits_at_a_standby_end_repeats_until_its_release` and
  `a_hold_released_while_it_waits_does_not_repeat_after_a_standby_end`. The repeat sends in
  the time until that release reaches the actor. Accepted by the owner.
- [A sequence from before the standby sends its next steps after the wake] → its steps watch
  `send_stop` from the time the first step has the command lock; test
  `a_standby_end_stops_a_remote_run_that_sends`.
- [The press that woke the Remote is dropped] → a single command and a run that waits are not
  ended; tests `a_command_that_waits_for_a_connect_is_sent_after_a_standby_end`,
  `a_sequence_that_waits_for_a_connect_is_sent_after_a_standby_end` and
  `a_sequence_that_waits_for_the_lock_is_sent_after_a_standby_end`.
- [A run that waits for the command lock is not ended by a new command] → the first step
  watches `run_stop` until it has the lock; test
  `a_new_command_stops_a_sequence_that_waits_for_the_lock`.
- [The steps of the run that woke the Remote started before the actor got `StandbyEnded`] → the
  run counts as a run that sends and ends after the steps it has sent. This needs the command
  to reach the actor, and its first step to take the command lock, before the link task runs. The
  Remote sends `exit_standby` before the command. Accepted; the sim step `suspended_wake` finds it.
- [A held button that wakes the Remote does not repeat] → by Decision 3 it repeats when its
  first send has not ended at `StandbyEnded`. A hold whose repeat started before the actor got
  `StandbyEnded` ends there; the user holds the button again. This needs the first send to
  end before the link task runs.
- [A command from before the standby still waits at the suspend] → it is sent after the wake
  (Decision 5). It has at most 9 seconds by the clock of the driver; the clock may not count a
  system suspend.
- [A second standby comes before the actor handles `StandbyEnded`] → the link counts the new
  release, and its next turn sends `Disconnect`, which stops everything as today.
- [A wake and a second release before the link looks] → the receiver is not wanted, and
  `release` sends `Disconnect`; test `a_wake_that_is_not_wanted_anymore_disconnects`.
- [A second standby and wake before `release` runs] → `release` takes the releases up to the
  wake as seen, so the link does not find them again; test
  `a_release_with_its_wake_takes_the_releases_as_seen`.
- [A release from before the `Connect` of the link disconnects that connect] → `wake` takes
  the releases so far as seen when the link has no open `Connect`; tests
  `a_standby_before_the_connect_does_not_disconnect` and
  `a_wake_without_a_connect_takes_the_releases_as_seen`.
- [A connection that died in the suspend] → as today: the keep-alive, a read or the next
  command finds it, and the reconnect rules apply. `StandbyEnded` ends the telnet wait as a
  `Connect` does.
- [`StandbyEnded` in the wait of an earlier `Disconnect`] → the connection is kept, as for a
  `Connect`; test `a_standby_end_in_a_disconnect_wait_keeps_the_connection`. After a setup
  change in that wait, the actor connects again, as for a `Connect`.
- [The receiver is removed or the actor stops between the messages] → `StandbyEnded` goes to a
  closed mailbox and is dropped, as `Disconnect` is.
- [A new command, a release, a `Disconnect` or a close does not end a run or a repeat] → `stop_runs`
  gives both channels a new value; the tests of the runs and holds from before the change pass as they are.

## Migration Plan

Nothing to migrate: no stored data changes. Verification target: the link tests with
`TestDriver` and a simulated Remote (`src/driver/link.rs`), the actor tests against the fake
telnet and HTTP receiver (`src/device/actor/command_tests.rs`), the allocation tests; built with
the default features, without them and with `sensitive-logs`. Then `tools/remote-sim` with a
real receiver: the step `suspended_wake`, and `standby` and `quick_wake`, which must still pass.
The real Remote check is part of the next Remote test: a button that wakes the Remote is sent.

Receiver run on 2026-12-25 (AVC-A10H, `tools/remote-sim`): `standby` and `quick_wake` passed.
`suspended_wake` passed in both cases: the driver read the standby and its end together, the
link logged "standby ended before it was seen, ending the runs that send", the run stopped
after 2 steps and the connection stayed. The second step of the run was due while the driver
was paused and went out when the driver ran again, before the stop. A first run of the step
failed for that reason in the check itself: it read the dimmer before the receiver had
reported that step. The step now waits until the dimmer has had one value for 1 s.

## Open Questions

None. The owner decided to port the model of the Apple TV driver, also for a hold that waits
(Decision 3).
