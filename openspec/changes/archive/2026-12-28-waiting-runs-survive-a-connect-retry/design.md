# Design

## Context

Current State Analysis, measured at commit `0abb9d7` (`main`). See proposal.md, Why, for the
motivation.

The connect (`src/device/actor/connect.rs`):

- `start_connect_for_remote` (`:425`) sets `retry_at_once` (`:427`) when a Remote asks for the
  receiver while a connect runs. `DeviceMsg::Connect` and `DeviceMsg::StandbyEnded` both end
  there.
- `connect_failed` (`:120`) calls `lost_connection` (`:271`), which calls `close` (`:289`).
  With `retry_at_once` and `want` it then calls `connect_anew` (`:400`): the next connect starts
  in the same handler. Else the reconnect timer is set.
- `close` raises the attempt, calls `stop_runs` (`:303`) and clears the early receiver. It has
  one form for its 5 call sites: `lost_connection` (`:272`), `reconnect_now` (`:390`),
  `disconnect` (`:961`, `:984`) and `stopped` (`mod.rs:641`). `connect_failed` reaches it
  through `lost_connection`.
- The connect result reaches `connect_failed` only from the callback of the connect future
  (`:109`). `self.avr` is set only in `on_connected` (`:256`), and `connect_now` starts only
  without a connection. So there is no connection when a connect fails.

The commands (`src/device/actor/command.rs`):

- `stop_runs` (`:654`) gives `run_stop` and `send_stop` a new value. `stop_sends` (`:665`)
  gives only `send_stop` one. Today only `standby_ended` calls `stop_sends` (ADR 0071).
- `spawn_run` (`:126`): a remote run subscribes to `run_stop` and waits for the running connect
  until its deadline. A new value ends the wait as stopped (`:145`): the log gets
  `stopped, steps sent: 0` at debug and nothing is sent. The run takes its receiver from
  `self.avr` after the wait, so a run never sends before a connect has ended.
- `held_repeat` (`:672`) subscribes to `run_stop` when the hold comes. `spawn_repeat` (`:696`)
  starts no repeat when that receiver has a new value (`:704`).
- A single command asks the actor again after a failed send (`send_again`), so it waits for the
  next connect and is sent.
- A first send that goes to the receiver of a running connect stops when the attempt changes
  (`send_command`, `:340`).

Tests: no test fails a connect while a run or a hold waits. The `StandbyEnded` rules of ADR 0071
have no test for a reconnect wait, for one mailbox batch with a command while connected, for
`start_connect_for_remote` in `standby_ended`, and for a new value of `sends` while the first
step of `run_steps` waits for the lock.

Docs: `docs/ARCHITECTURE.md:198`-`:201` (a `Connect` while a connect runs), `:320`-`:324` (a
closed connection ends a run) and `:361`-`:367` (`stop_runs` and `stop_sends`).

## Goals / Non-Goals

**Goals:**

- A remote run that waits for a connect is sent when that connect fails and the next one, which
  starts at once, works in the time of the command.
- A hold whose first send still waits (for the connect or for the command before it) at such a
  failed connect is sent and repeats until its release.
- Each other close ends every run and hold, as today.

**Non-Goals:**

- A failed connect whose next try waits for the reconnect timer. A command fails at once in
  that time, so a run and a hold end too.
- A longer deadline. A run waits at most until the deadline of its command.
- A first send that goes to the receiver of the failed connect in the pass of the actor in
  which the connect fails. It is not sent, as a single command in that place is not sent today
  (`send_command`, "not sent: standby or a new wake-up"), and its hold does not repeat.
- A hold whose first send failed on the receiver of the failed connect, with nothing sent. The
  connect then fails with a retry, and the send goes to the next connection (`send_again`).
  The hold does not repeat: the close keeps a hold only while its first send still waits
  (Decision 4).
- A sim step. `tools/remote-sim` cannot make a receiver fail one connect and accept the next.

## Decisions

1. **A close has a kind.** `CloseKind::Plain` is each close of today. `CloseKind::ConnectRetry`
   is the close in `connect_failed` when the next connect starts at once (`retry_at_once` and
   `want`). `close` and `lost_connection` keep their names and use `Plain`, so no other caller
   changes. `close_for` and `lost_connection_for` take the kind. This is the form of the Apple
   TV driver.
   - Alternative: a flag on the actor that `close` reads. Rejected: a flag that one caller sets
     for the next call is easy to leave set.
2. **The retry close calls `stop_sends`, not `stop_runs`.** `run_stop` gets no new value, so a
   run that waits and a hold whose first send still waits (for the connect or for the command
   before it) are kept. `send_stop` gets one, so
   a repeat on the receiver of the failed connect ends; `early_end` ends it too. No run sends
   at that point: a run takes its receiver from the live connection only, and a failed connect
   had none (see Context). A run from an older connection has seen the `stop_runs` of the close
   of that connection.
   - Alternative: no stop at all at the retry close. Rejected: a repeat on the early receiver
     would then depend on `early_end` alone.
3. **A run that waits, waits again.** The wait of a run ends when the attempt changes, also at
   the retry close. When the wait ended without a stop, there is no receiver, a connect that
   commands wait for runs (`running_connect`) and the deadline has not passed, the run waits
   for that connect with the same values (`WaitingRun`). Only the retry close gives this
   state: each other close and each new command give `run_stop` a new value first.
   - Alternative: the run asks the actor again from its future, as `send_again` does for a
     single command. Rejected: the wait of the run already ends in a callback of the actor,
     which has the state.
4. **A hold whose first send went to the receiver of the failed connect does not repeat.** The
   hold keeps the attempt of the connect whose receiver its first send uses
   (`HeldRepeat::early`). `spawn_repeat` starts no repeat when that attempt has a new value.
   Without this, the retry close would let such a hold repeat on the next connection after a
   first send that was cut. The rule is the one of the Apple TV driver: the close keeps a hold
   only while it has sent nothing.
5. **The repeat clock of a hold starts at the start of the send that went to the receiver.**
   `send_to` and `send_again` return that time, and `spawn_repeat` gets it. A first send that
   waited for the next connect in `send_again` then has its first repeat one pace later, as
   each other hold.
   - Alternative: the time before the first try, which includes the wait. Rejected: the first
     repeat then comes right after the first send, so the volume moves one step too early.

The rule of Decisions 1 to 4 is recorded in ADR 0072.

## Risks / Trade-offs

Bounds: none new. A run waits until the deadline of its command (9 seconds), as before; after
it the log says `not sent: no time left after <n> ms`. Each further wait needs one more failed
connect that a Remote asked for, so the waits are bounded by the same deadline. A hold is
bounded by the deadline of its first send and then by its release. A hold or a single command
that has already asked the actor again (`send_again`) waits for one more connect only.

What the Remote user sees: between the failed connect and the end of the next one, the
entities are unavailable. They are available again when the next connect works. The answers
of the commands do not change: a run is answered OK when it starts to wait, and a hold or a
single command is answered when its send ends or its time is over.

Failure Mode Analysis (the connection and reconnect to the receiver, receiver commands that
change device state, the volume):

- [A run or a hold from before a standby, a `Disconnect`, a lost connection or a setup change
  goes on] → those closes are `CloseKind::Plain` and call `stop_runs`; the tests of the runs
  and holds from before the change pass as they are, and both new tests also run without the
  request of a Remote.
- [A repeat on the receiver of the failed connect goes on and the volume rises] → `stop_sends`
  and `early_end` end it; test `a_hold_during_the_start_ends_at_a_failed_connect_that_is_retried`.
- [A hold repeats after a first send that the close cut] → Decision 4; tests
  `a_hold_that_ended_before_its_first_send_ended_does_not_repeat` (`HeldRepeat::ended`) and
  `a_hold_in_flight_at_a_failed_connect_that_is_retried_does_not_repeat` (the actor gives the
  hold the attempt of the connect whose receiver its first send uses).
- [The first repeat of a hold that waited comes right after its first send] → Decision 5; test
  `a_hold_whose_first_send_waits_for_the_next_connect_repeats_at_its_pace`.
- [A kept hold repeats with nobody at the Remote] → the hold came less than 9 seconds before,
  from a Remote that is awake, and the release of the library ends it. A release before the
  first send has ended starts no repeat, as today.
- [A run waits without end] → the deadline of its command bounds each wait; test
  `a_sequence_that_waits_for_a_retried_connect_is_not_sent_after_its_deadline`.
- [A run that waits again ignores a new command] → the run keeps its subscription to
  `run_stop`; test `a_new_command_ends_a_sequence_that_waits_for_a_retried_connect`.
- [A run is sent late, after the user gave up] → at most 9 seconds after the command, as for a
  run that waits for a slow connect today.
- [The retry close is used with a live connection] → `close_for` has a debug assert: the kind
  needs `want` and no connection.
- [The next connect fails too] → without a new request of a Remote the close is `Plain` and
  ends the run and the hold. With one, a run waits again at each retry, until its deadline. A
  hold or a single command that has already asked the actor again (`send_again`) waits for
  one more connect only: when that connect fails too, it is not sent, the answer is `Timeout`,
  the log says `not sent: no time left after <n> ms`, and a hold does not repeat. A hold that
  still waits for the command lock is kept.

## Migration Plan

Nothing to migrate: no stored data changes. Verification target: the actor tests against the
fake telnet and HTTP receiver (`src/device/actor/command_tests.rs`), the one-turn actor tests
(`src/device/actor/connect_tests.rs`) and the unit tests of `run_steps` and `HeldRepeat`; built
with the default features, without them and with `sensitive-logs`.

No run of `tools/remote-sim` and no Remote test: the case needs a receiver that fails one
connect and accepts the next within seconds, and a Remote that asks in between. The sim cannot
make a real receiver do that. The Apple TV driver came to the same result for its change. The
unit tests are the evidence.

## Open Questions

None. The owner decided to port the rule of the Apple TV driver.
