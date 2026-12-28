# Proposal

## Why

A button that wakes the Remote can lose most of its steps. The driver on the Remote is suspended
with the Remote. After the resume it finds `enter_standby`, `exit_standby` and the command of
the button at once. When the receiver is still connected, the command starts to send at once.
The link then tells the device actor that a standby ended (`StandbyEnded`), and the actor ends
the runs that send:

- A remote sequence or a repeat that woke the Remote ends after its first step.
- A held button (`UC_PRESS_AND_HOLD`) that woke the Remote is sent once and does not repeat.

The command handler and the link are two tasks, and nothing orders their messages to the actor.
ADR 0071 named this as a cost. The first run of the `suspended_wake` step of `tools/remote-sim`
on a receiver found it: the run of the wake-up was cut 50 ms after its first step.

## What Changes

- The link and the command handlers of a receiver share a release gate. The first of them that
  finds a release of the receiver, with the receiver wanted again, tells the actor that the
  standby ended.
- A command handler that is first sends `StandbyEnded` before its command. The link then sends
  no second `StandbyEnded`.
- The link works as today when it is first, and for a standby that goes on (`Disconnect`).
- The device actor does not change.

Integration API messages: the events `enter_standby` and `exit_standby`, and `entity_command`
(every command of every entity; the effect is on `send_cmd`, `send_cmd_sequence` and the
press-and-hold commands of the remote entity and the media player). No new message and no new
entity feature.

Receiver commands: none new. The change decides which commands that change the receiver state
are sent after such a wake-up: the later steps of a sequence or a repeat that woke the Remote,
and the repeats of a held button that woke it (for example `MVUP`). The repeats go on until the
release.

No change to `config.json`. No new dependency.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `remote-entity`: a run that wakes the Remote is sent in full, also while the receiver is
  connected.
- `press-and-hold`: a hold that wakes the Remote repeats until its release, also while the
  receiver is connected.
- `remote-simulator`: the spec of the step `suspended_wake` says what the tool does: the command
  of the wake-up has a repeat of 3, and the step checks in the driver log that its run started
  to send and was not cut. The tool does not change.

## Impact

- Driver: `src/driver/release_gate.rs` (new: `ReleaseGate`, `Held`), `src/driver/handlers.rs`
  (`queue`, `send`, the five handler types), `src/driver/entity_set.rs` (`Entities::gate`,
  `add_entities`, `add`), `src/driver/link.rs` (`release`, `wake`), `src/driver/mod.rs`.
- Tests: `src/driver/release_gate.rs`, `src/driver/link.rs`, `src/driver/handlers/tests.rs`,
  `src/device/actor/command_tests.rs`.
- Specs: the requirement of `remote-simulator` for the command of the wake-up.
- Docs: `docs/ARCHITECTURE.md`, `CHANGELOG.md`, and the new ADR 0073 with its line in
  `docs/adr/README.md` (see adr.md).
- Users: a sequence, a repeat or a held button that wakes the Remote is sent in full.
