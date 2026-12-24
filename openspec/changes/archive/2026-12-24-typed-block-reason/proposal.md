# Proposal

## Why

A command that is not possible is answered OK and logged with its reason
([ADR 0017](../../../docs/adr/0017-answer-ok-when-the-user-can-send-again.md)). The reason is a
`String` today. Two problems follow. The level of the log line is picked by a compare of the
reason with the two texts of the Dirac Live filter, so a changed text or a new reason can change
a level without a compile error. And each refused button press builds a `String`, also when the
log line is not written; the driver runs on the Remote, where allocations count
([ADR 0037](../../../docs/adr/0037-allocation-tests-guard-hot-paths.md)).

## What Changes

- `ServiceError::Blocked` carries a typed reason, `BlockReason`, with five variants: `NoCommand`
  with the command name, `FilterActive`, `FilterNotKnown`, `State` with a fixed text and `Text`
  with a text that has data.
- One function gives the level of the log line, `BlockReason::level`. The device actor and the
  command parse both ask it. The text compare (`blocked_level`, `speakers::is_reason`) and the
  two text constants are removed.
- The text of a reason is built when it is written. A command name is borrowed when it is static.
- Two allocation tests with the exact count 0: the parse of a media player command without a
  receiver command, and the Dirac Live check under an active filter.
- The living spec of `command-execution` gets two corrections. One scenario named a log text
  that the driver never wrote (`Not possible: ` in the log line; the log line has `ignored: `).
  And the level of the log line of each reason is stated: info for a Dirac Live reason, debug
  for the others.

Nothing changes for a user: the same answers, the same log words, the same texts and the same
levels.

Integration API messages and entity features: none new, none changed.

Receiver commands: none. The change sends nothing and holds nothing back that was sent before.

No change to `config.json`. No new dependency.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `command-execution`: the text of the log line of a blocked command in one scenario, and the
  level of the log line for each reason. Both describe what the driver does at `503f59c`.

## Impact

- Driver: `src/errors.rs`, `src/entities/speakers.rs`, `src/entities/media_player.rs`,
  `src/entities/mod.rs`, `src/entities/switch.rs`, `src/entities/number.rs`,
  `src/entities/select.rs`, `src/entities/command/mod.rs`, `src/device/commands.rs`,
  `src/device/actor/command.rs`.
- Tests: `src/entities/alloc_tests.rs`, `src/entities/command/tests.rs`,
  `src/device/command_tests.rs`, `src/device/actor/command_tests.rs`,
  `src/device/actor/state_tests.rs`, and the tests in the driver files above.
- Sim: no file changes. Its test `refused_codes_match_the_driver_source` reads
  `src/errors.rs` and `src/driver/handlers.rs`; the lines that it reads keep their form.
- Docs: `docs/ARCHITECTURE.md`, the new ADR 0065 and its line in `docs/adr/README.md`.
- Users: none. No `CHANGELOG.md` entry.
