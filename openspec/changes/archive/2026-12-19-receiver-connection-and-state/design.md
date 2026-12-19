# Design

## Context

Current State Analysis, at commit `c1cbe4b` (`main`). The values of the timers and limits are
in the specs of this change; the code has them as named constants.

- One `DenonActor` per receiver (`src/device/actor/`) owns the connection, the reads, the
  commands and the HEOS player. One `DeviceLink` per receiver (`src/driver/link.rs`) connects the
  actor to the device in `ucr-integration`; the actor gets `DeviceMsg` values and sends
  `DeviceEvent` values (`src/device/mod.rs`).
- Connect and reconnect: `DenonActor::connect` and `schedule_reconnect`
  (`src/device/actor/connect.rs:43`, `:387`). The reconnect wait is the `RetryPolicy` default of
  `ucr-integration`.
- Connect timing and the start reads: the constants at `src/device/discovery.rs:23-52`, and the
  telnet wait, the telnet retry and the page retries further down in the same file. Other
  receiver timing is the library default.
- Reads after the start: `link_changed` runs `relink_refresh` when telnet opens again
  (`src/device/actor/connect.rs:835`, `:479`).
- State: the send timing and `start_pending` in `src/device/actor/state.rs`.
- Link: `apply`, `Known` and `replay` in `src/driver/link.rs`. `apply` leaves out a value equal
  to the known one, and `ucr-integration` does not add it back.
- Commands: the handlers answer after the parse (`src/driver/handlers.rs`); the wait and the
  queue are in `src/device/actor/command.rs`; `ServiceError::answers_ok` is in `src/errors.rs`.
- HEOS and position: `take_position` and `position_now` in `src/device/actor/heos_player.rs`;
  `PositionFilter` in `src/driver/position.rs`.
- Tests: the test files in `src/device/actor/` (for example `connect_tests.rs` and
  `state_tests.rs`) and the test modules of the files above.

## Goals / Non-Goals

**Goals:**

- Write down the behavior of the six capabilities as it is at `c1cbe4b`.
- Record the decisions behind it as ADRs 0015 to 0023, 0043 and 0044.

**Non-Goals:**

- Any change of the code or of `config.json`.
- The entity kinds, their attributes and their commands: the entity specs own them.
- The setup, the probe and the device manager: other backfill changes own them.

## Decisions

### Connect only what a Remote uses

The link follows `Wanted` of `ucr-integration` and sends `Connect` and `Disconnect`; a command
connects too (`start_connect` sets `want`). Alternatives: connect all receivers, an idle timer.
See ADR 0015.

### Answer at once, send within 9 seconds

The handler parses and queues (`DeviceAddr::try_send`) and answers; the actor logs errors.
Alternative: the handler waits for the actor. See ADR 0016. A refusal the user can send again
answers OK (`answers_ok`); alternative: an error for each failure. See ADR 0017.

### Keep known values during the start; show unavailable, not stale values

The actor marks its sends with `start_pending`; `Attributes::keep_known` keeps a known value of
the link for each attribute that the send does not know. A `Disconnected` status with `wanted`
shows `Unreachable`; without it the states stay. A connect again at once has the status
`Connecting` and keeps what the Remote shows. Alternatives: a 1 s hold of the first send, empty
values, keep all values on every disconnect, unavailable during a connect for a setup change.
See ADRs 0018 and 0019.

### One position model

The actor gives the pair for the time of the send (`position_now`); the link pre-filter is the
only place that compares sent pairs. The actor decides only when to take a new HEOS position
(`take_position`; see media-position, "A new HEOS position is taken only when it moved").
Alternatives: count on in a cache, send as reported, send every pair. See ADR 0020.

### HEOS inside the actor; timing in the library; restart a slow start

HEOS is a second link of the actor (ADR 0021). Receiver timing is the library default (ADR
0022). The reconnect wait is the `RetryPolicy` of `ucr-integration`; alternative: a wait of 2 s
times the tries (ADR 0043). The driver asks single typed queries, only for values that the
receiver may have (ADR 0044). A slow start is started again (ADR 0023).

### At most 8 waiting commands

A burst of presses is not sent late: see command-execution, "At most 8 commands wait".
Alternative: no limit.

### Bounds

Each value is stated in the named requirement.

| Bound | Value | Requirement |
|---|---|---|
| Reconnect wait | 0.5 s, doubled per failed try, at most 30 s, up to a fifth shorter at random; at least 50 ms after the failed try | receiver-connection: A failed connect is tried again with a growing wait |
| Disconnect wait for a running command | 2 s | receiver-connection: A disconnect waits for a running command |
| Connect timeout (HTTP) | 0.25 s (web interface 1 s, 3 s on Windows) | receiver-connection: Short connect timeouts and fast tries after a wake-up |
| Fast tries after a network error | every 50 ms for 3 s | receiver-connection: Short connect timeouts and fast tries after a wake-up |
| Stall limit | 3 × fastest of 5 starts, at least 0.2 s, off above 2 s, at most 4 restarts | receiver-connection: A slow start is started again |
| Telnet keep-alive | power query after 10 s, lost after 20 s | receiver-connection: A silent telnet link is checked and counted as lost |
| Telnet that the start could not open | every 50 ms until 3 s after the connect start, then 0.5 s doubled up to 30 s | receiver-connection: Telnet that the start could not open is opened again |
| Failed HTTP reads | 3 in a row | receiver-connection: Three failed HTTP reads connect again at once |
| HTTP read interval | 10 s | receiver-connection: A lost telnet link is covered by HTTP reads |
| Change collection | 50 ms | entity-state: Changes are collected before a send |
| First send wait for HEOS | 1 s | entity-state: The first send waits for HEOS on network audio |
| Start answers | 30 s | entity-state: Known values stay while the start answers |
| Connected hold of the link | 1.5 s | entity-state: A connection shows after the first states |
| Command deadline | 9 s, the wait ends 1 s before | command-execution: A command has 9 seconds |
| Waiting single commands | 8 | command-execution: At most 8 commands wait |
| HEOS command | 5 s, busy resend after 0.25 s | command-execution: HEOS commands have their own limits |
| Reload of dependent values | 1.5 s after the change, once more after 4 s | receiver-reads: Values that depend on a change are asked again |
| Web pages of the start | 3 more reads, 4 s apart | receiver-reads: Reads of the start that failed are tried again |
| Unanswered telnet queries of the start | answers wait at most 25 s; once more 4 s after the page retries | receiver-reads: Reads of the start that failed are tried again |

## Risks / Trade-offs

Failure Mode Analysis (connection and reconnect, the entities and messages the Remote gets,
standby of the Remote):

- [The network of the Remote is down after a wake-up] → network errors are tried again every
  50 ms for 3 s; a stalled start is started again.
- [A receiver drops telnet but answers HTTP] → status stays connected; HTTP reads every 10 s.
- [A receiver stops answering] → telnet counts as lost; then HTTP reads show the entities as
  unavailable and connect again (receiver-connection, "A failed HTTP read shows the entities as
  unavailable").
- [Another receiver answers at the stored address] → it is not used; the entities show
  unavailable at once; the receiver is looked up by its ids.
- [The user saves a setup change of the address, the connection mode or the signal check time,
  or one that clears the stored missing sources] → the driver connects again at once; the
  entities keep their states during this connect, and show unavailable only if it fails.
- [The Remote wakes while a reconnect try runs] → commands wait for that try; if it fails, the
  next connect starts at once.
- [A command waits for a connect that never ends] → the wait ends 1 s before the 9 s limit; the
  answer is already OK; the log has a line.
- [A burst of presses during a connect] → at most 8 commands wait; later ones are not sent.
- [A command is sent twice] → a second send only when the first was surely not sent; never for
  HEOS or multi-step remote commands.
- [Standby during a command] → the disconnect waits up to 2 s for it.
- [The Remote shows an empty state after a wake-up] → known values stay while the start answers.
- [A value changed during the standby] → it shows for up to 30 s, until the receiver reports it.
- [The progress bar jumps back after a wake-up] → the next pair goes out with the position of
  now.
- [The wall clock steps] → the actor takes the HEOS position again (media-position, "A step of
  the wall clock takes the position again").

Trade-off: answering at once means that the Remote never sees a failure at the receiver; the log
has it (ADR 0016).

## Migration Plan

Nothing to migrate: this change records behavior that exists. Verification target: the unit and
end-to-end tests named in `tasks.md` (`TestDriver`, default features), and the `tools/remote-sim`
checks named there with a real receiver.

## Open Questions

None.
