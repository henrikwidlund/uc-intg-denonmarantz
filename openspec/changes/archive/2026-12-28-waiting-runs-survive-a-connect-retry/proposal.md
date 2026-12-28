# Proposal

## Why

A button that the user presses right after the Remote woke can be lost. The Remote asks for the
receiver while a connect of the driver runs. When that connect fails, the driver starts the next
one at once, because a Remote wants the receiver now. But the close of the failed connect ends
the remote runs and the holds, as each close does:

- A held button (`UC_PRESS_AND_HOLD`) whose first send still waits is sent once on the next
  connection and does not repeat. The user holds volume up and gets one step.
- A remote sequence or repeat that waits for the connect is not sent at all. The Remote already
  got the answer OK, and the log has only a debug line.

A single command that waits for the connect is sent on the next connection. The Apple TV driver
lost the same button presses and fixed that (its change `keep-waits-through-connect-retry`). A
compare of the two drivers found the same problem here.

## What Changes

- The close of a failed connect that the driver retries at once keeps what has sent nothing and
  still waits: a remote run that waits for the connect, and a hold whose first send still waits
  (for the connect or for the command before it).
- A remote run that waits then waits for the next connect, until the deadline of its command
  (9 seconds after the command came), and is sent when that connect works.
- A kept hold is sent on the next connection and repeats until its release. Its first repeat
  comes one pace after the start of its first send.
- A repeat that already runs on the receiver of the failed connect ends, and a hold whose first
  send went to that receiver does not repeat.
- Each other close works as today and ends every run and hold: a lost connection, a
  `Disconnect`, standby, a setup change, and a failed connect whose next try waits for the
  reconnect timer.

Integration API messages: `entity_command` (`send_cmd`, `send_cmd_sequence` and the
press-and-hold commands of the remote entity and the media player). No new message and no new
entity feature.

Receiver commands: none new. The change decides which commands that change the receiver state
are sent after such a failed connect: the steps of a run that waited, and the first send and the
repeats of a hold that waited (for example `MVUP`). The run and the hold came less than 9
seconds before their first send. The repeats go on until the release.

No change to `config.json`. No new dependency.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `remote-entity`: a run that waits for a connect that fails is sent after the next connect when
  that one starts at once.
- `press-and-hold`: a hold whose first send still waits (for the connect or for the command
  before it) at such a failed connect is sent and repeats until its release.

## Impact

- Driver: `src/device/actor/mod.rs` (`CloseKind`), `src/device/actor/connect.rs`
  (`connect_failed`, `lost_connection_for`, `close_for`), `src/device/actor/command.rs`
  (`spawn_run`, `wait_for_run`, `HeldRepeat`, `spawn_repeat`, `send_to`, `send_again`, `command`,
  which sets `HeldRepeat::early`, and `answer_by`, for the result type).
- Tests: `src/device/actor/command_tests.rs`, `src/device/actor/connect_tests.rs`,
  `src/device/actor/command.rs`, `src/device/command_tests.rs`, and the shared helper
  `end_connect` in `src/device/actor/tests.rs`. Tests are also added for rules of ADR 0071 that
  had none.
- Docs: `docs/ARCHITECTURE.md`, `CHANGELOG.md`, and the new ADR 0072 with its line in
  `docs/adr/README.md` (see adr.md).
- Users: a sequence or a held button that is pressed while the Remote wakes is not lost when one
  try to connect fails and the next one works.
