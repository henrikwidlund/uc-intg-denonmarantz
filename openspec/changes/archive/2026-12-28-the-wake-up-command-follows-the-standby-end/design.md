# Design

## Context

Current State Analysis, measured at commit `010dab9` (`main`). See proposal.md, Why, for the
motivation. The SDK lines are from `ucr-integration` at its pinned revision `e04c7f8`.

The log of the device test, with the Remote in standby while the driver process was stopped:

```text
29.105040 enter_standby in
29.105135 exit_standby in
29.105190 entity_command send_cmd in
29.105687 actor: sending "DIM ?" after 0 ms
29.105734 link: standby ended before it was seen, ending the runs that send
29.105757 actor: standby ended before it was seen, the runs that send end
29.156647 actor: "DIM ?" stopped, steps sent: 1
```

The library (`ucr-integration`):

- The engine handles the three messages in order. A change of the use of a device is written
  to a `watch` value at once (`engine/mod.rs:704`-`:722`, `Effect::Use`), before the command is
  given to its handler. A command in standby ends the standby and wakes the device first
  (`engine/core.rs:2090`-`:2104`, `:1920`-`:1937`).
- `Wanted` (`device.rs:385`) keeps what it has seen for each clone. `Wanted::released`
  (`device.rs:477`) returns at once when the device was released since the last call of that
  clone, also when the device is wanted again.
- `CommandHandler` needs `Send + Sync` (`entity/handle.rs:191`).

The driver:

- All tasks run on one thread (`src/main.rs:33`, `current_thread`, in a `LocalSet`). The
  command handler and the link are two tasks. Each of them queues its message to the actor in a
  step without an `.await`.
- `queue` (`src/driver/handlers.rs:139`-`:149`) sends the command with `actor.try_send`. All
  five handlers (media player, remote, select, switch, number; `:34`-`:121`) call `send`
  (`:125`), which calls `queue` (`:131`). A hold, a release and a stop are commands of the same
  path (`EntityCommand::PressAndHold`, `EntityCommand::MediaPlayerPressAndHold`, `:40`-`:44`
  and `:63`-`:67`).
- The link (`src/driver/link.rs`) has two clones of `Wanted` (`:184`-`:185`). Its loop waits
  for a release only while its `Connect` is open (`:217`). `release` (`:241`-`:266`) sends
  `StandbyEnded` for a release with its wake after which the device is wanted (`:251`), else
  `Disconnect` (`:262`). `wake` (`:274`-`:286`) sends `Connect`; without an open `Connect` it
  takes the releases so far as seen first (`:275`-`:277`). The start of the link is such a wake
  (`:187`-`:189`).
- The handlers are made in `src/driver/entity_set.rs`: `add_entities` (`:73`-`:109`) and `add`
  (`:161`-`:200`). `Entities` (`:39`) is the value that the manager gives to the link
  (`src/driver/manager.rs:117`, `:461`).
- The manager takes the `Wanted` of the link right after the device was added
  (`src/driver/manager.rs:395`). A restart after a panic makes a new actor and a new link with a
  new `Wanted` (`:524`-`:527`); the entities and their handlers stay.
- The actor: `standby_ended` (`src/device/actor/connect.rs:950`-`:957`) calls `stop_sends`
  (`src/device/actor/command.rs:735`) and then `start_connect_for_remote` (`connect.rs:447`),
  which is all that `DeviceMsg::Connect` does (`src/device/actor/mod.rs:616`). `stop_sends` ends
  a remote run that has started to send, before its next step, and the repeat of a hold.

Tests: `a_standby_end_stops_a_remote_run_that_sends`
(`src/device/actor/command_tests.rs:2566`) shows the order without the gate: a run that sends
ends at a `StandbyEnded`. `a_command_in_one_batch_with_a_standby_end_is_sent` (`:2702`) covers
a command and a `StandbyEnded` in one mailbox batch. No test has a `StandbyEnded` and then a
run. No test has a link and a command handler together with a standby.

Docs: `docs/ARCHITECTURE.md:110`-`:121` (the link and `StandbyEnded`), `:281`-`:285` (the
handler), `:330`-`:337` (remote runs) and `:379`-`:381` (holds).

## Goals / Non-Goals

**Goals:**

- The actor gets `StandbyEnded` before each command that the handler queues after the wake.
- The actor gets one `StandbyEnded` for a standby with its end.
- A standby that goes on still gives `Disconnect`, and the rest of the link works as without
  the gate.

**Non-Goals:**

- A change of the device actor or of its messages.
- A change of `ucr-integration`.
- A change of `tools/remote-sim`: its step `suspended_wake` already has the case. Its spec
  gets the check of the run of the wake-up, which the tool already does.
- A command that the parse refuses. It queues nothing and takes nothing from the gate; the
  link sends `StandbyEnded`.

## Decisions

The line numbers in this section are of the code of this change. The line numbers in Context
are of commit `010dab9`.

1. **A release gate that the link and the handlers share.** `ReleaseGate`
   (`src/driver/release_gate.rs`) holds one more `Wanted` of the device behind
   `Arc<std::sync::Mutex<..>>`. `hold` locks it. `Held::take_standby_end` is true when the
   device is wanted now and `Wanted::released` has a release; the releases so far are then
   seen. `Held::forget` takes the releases as seen without a result.
   - Alternative: the handler sends `StandbyEnded` for every command after a wake, without a
     shared value. Rejected: the link would send a second one after the command.
   - Alternative: an atomic flag that the link sets. Rejected: the link is the late one.
   - Alternative: a standby number in the command and in `StandbyEnded`, so that the actor ends
     only older runs. Rejected: the handler still needs the gate to know of a pending release,
     as the library does not give its counters, and the actor gets more code on the stop and
     hold paths for no gain.
   - Alternative: the link forwards the commands, so that one task orders both. Rejected: each
     command gets one more channel hop and waits while the link waits for the library, which
     slows a press and the pace of a hold.
2. **The handler holds the gate while it queues.** `queue` (`src/driver/handlers.rs:160`)
   holds the gate, queues `StandbyEnded` when `take_standby_end` is true (`:167`), and then the
   command. The lock is the order between the two tasks: the link sends its `StandbyEnded`
   while it holds the gate too.
3. **The link asks the gate before it sends `StandbyEnded`.** `release`
   (`src/driver/link.rs:254`) sends it only when `take_standby_end` is true (`:260`-`:261`).
   The rest stays: `forget_pair`, `RefreshPosition` when connected, and the open `Connect`.
4. **A handler takes no release while the device is not wanted.** `take_standby_end` reads
   `Wanted::get` first (`src/driver/release_gate.rs:66`). The link decides on `Disconnect` from
   its own clones, so it does not need the release of the gate. But a wake that follows must
   still find the release: else neither the handler nor the link would send `StandbyEnded`.
5. **The link forgets the releases of the gate when it has handled them in another way:** at
   `Disconnect` (`src/driver/link.rs:284`), and at a wake without an open `Connect`, which is
   also its start (`:304`, called from `:196`).
6. **The gate is a field of `Entities`.** `add_entities` makes it from `DeviceHandle::wanted`
   before the first entity is added (`src/driver/entity_set.rs:84`), gives each handler a clone
   (`:90`, `:100`), and `add` gives a later handler a clone (`:178`). The link reads it from the
   entities that it has (`self.current.gate`). So no signature of `add_entities`, `sync` or
   `DeviceLink::new` changes, and the manager is not touched.
   - Alternative: the manager makes the gate from its `handle.wanted()`
     (`src/driver/manager.rs:395`) and gives it to `add_entities`, `sync` and
     `DeviceLink::new`. Rejected: about 25 call sites change for the same result, and the
     entities already are the value that the handlers and the link share.

The rule of Decisions 1 to 5 is recorded in ADR 0073.

Points that were checked:

- (i) A command from before the standby whose handler runs after the wake gets `StandbyEnded`
  before it. This is harmless: the actor would get the `StandbyEnded` of the link anyway, and
  a command after it is sent in full. Before the change, such a command could be cut.
- (ii) The handler can send `StandbyEnded` while the link has no open `Connect`: before the
  start of the link, or after a `Disconnect` when the link has not looked since. The actor
  then ends the runs that send and does what `Connect` does (`connect.rs:950`-`:957`,
  `:447`-`:454`, `:432`-`:441`): it sets `want`, connects when it is disconnected, keeps a
  connection in the wait of a `Disconnect`, and asks a running connect to retry at once. The
  `Connect` of the link right after is a second `Connect`. The link already sends two in a
  row when a second Remote starts to use the device (test
  `a_wake_connects_and_standby_disconnects`).
- (iii) A restart (`src/driver/manager.rs:524`-`:527`) keeps the entities, so the new link
  gets the same gate. Its start forgets the releases of the gate (`src/driver/link.rs:196`,
  `:304`). A command between the restart and the first turn of the new link can still find an
  old release: it sends `StandbyEnded` to the new actor, which is case (ii). Test
  `the_start_of_the_link_takes_the_releases_of_the_gate_as_seen`.
- (iv) Holds, releases, stops and the commands of the media player go through `send` and
  `queue` (`src/driver/handlers.rs:141`, `:148`, `:160`). No handler sends in another way.
- (v) A poisoned lock is used as it is (`src/driver/release_gate.rs:50`): `Wanted` stores what
  it has seen in one step, so the value is valid after a panic. Test
  `a_poisoned_gate_is_used_as_it_is`.
- `Wanted::get` and `Wanted::released` are two reads. All tasks run on one thread and the gate
  is not held over an `.await`, so the use cannot change between them. If it could: a release
  between the two reads is taken with the one before it, the handler sends `StandbyEnded`, and
  the link sends `Disconnect` for the new release from its own count.

## Risks / Trade-offs

Bounds: none new. No queue, timeout, retry or poll interval is added.

Cost for each command: one lock that nothing else holds, one read of the `watch` value and one
poll of `Wanted::released`. Nothing is allocated (test `alloc_look_without_a_release`). Nothing
is added for a receiver event (ADR 0037).

What the Remote user sees: a sequence, a repeat or a held button that wakes the Remote is sent
in full. The answers of the commands do not change.

Failure Mode Analysis (standby of the Remote, the connection to the receiver, receiver commands
that change device state, the volume):

- [A run or a hold from before the standby goes on, and the volume rises] → the actor still
  gets one `StandbyEnded` for a standby with its end, from the handler or from the link; test
  `a_command_before_the_link_sends_standby_ended_first` and the tests of ADR 0071, which pass
  as they are.
- [The actor gets two `StandbyEnded`, and the second one cuts the run of the wake-up] → the
  first one takes the release of the gate; tests
  `a_command_before_the_link_sends_standby_ended_first` and
  `a_command_after_the_link_sends_no_standby_ended`.
- [A handler takes the release of a standby that goes on, and the receiver stays connected] →
  the link sends `Disconnect` from its own count; the handler takes nothing while the device
  is not wanted; test `a_command_in_a_standby_leaves_the_disconnect_to_the_link`.
- [Neither the handler nor the link sends `StandbyEnded`] → the gate keeps a release until the
  device is wanted (Decision 4); test `a_release_without_a_wake_stays_in_the_gate`.
- [A normal wake after a long standby gets a `StandbyEnded`] → the `Disconnect` of the link
  forgot the release; test
  `a_command_after_a_standby_that_the_link_saw_sends_no_standby_ended`. If it came, it would
  do what `Connect` does (point (ii)).
- [A command from before the standby whose handler runs after the wake gets `StandbyEnded`
  before it and is sent in full, also a run with volume steps] → only a command that the
  library had not given to its handler when the driver was suspended: a handler queues its
  command in the call of the library, without an `.await`. A hold gets its release from the
  library (ADR 0071, item 3). ADR 0071 has the same cost for a command that waits in the actor
  (item 4 and its costs).
- [A kept hold repeats with nobody at the Remote] → the hold is the press that woke the
  Remote, and the release of the library ends it, as for each hold.
- [The lock blocks a command] → the gate is held only for a few steps without an `.await`, and
  all tasks run on one thread.
- [A panic while the gate is held] → the next holder uses the lock as it is (point (v)).

## Migration Plan

Nothing to migrate: no stored data changes. Verification target: the tests of the link with a
fake actor and the real command handlers behind a `TestDriver` (`src/driver/link.rs`), the unit
tests of the gate (`src/driver/release_gate.rs`), one actor test against the fake receiver
(`src/device/actor/command_tests.rs`), and then `tools/remote-sim --only suspended_wake` with a
real receiver, whose case with a command found the problem. Built with the default features,
without them and with `sensitive-logs`. No Remote test: the sim step stops the driver process as
the Remote does.

## Open Questions

None. The owner decided on the release gate.
