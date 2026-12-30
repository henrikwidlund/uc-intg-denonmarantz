# Proposal

## Why

The Remote shows an error that the user must close for each answer that is not OK. A button of
the remote entity with the command name `join`, `set_group`, `group_volume`, `seek` or
`play_media` gets such an error (400) today. These are command ids of the Integration API that
need a parameter. A command name of the remote entity has no parameter, so the integration
library refuses the name. But the receiver has no command for these five at all: with their
parameters, the media player already sends nothing and answers OK. The user cannot fix the error,
and each other command name without a receiver command (for example `fast_forward`) answers OK.

A compare with the Apple TV driver found the difference: that driver answers OK for its names of
this kind. The owner decided to do the same here for all five names.

## What Changes

- The command names `join`, `set_group`, `group_volume`, `seek` and `play_media` of the remote
  entity send nothing, are answered OK and write a line to the log: in `send_cmd`, in
  `send_cmd_sequence` and as the command of a held button (`UC_PRESS_AND_HOLD`). They answered
  with an error (400).
- A sequence with one of these names sends none of its commands, as for each other name without
  a receiver command.
- The command names that need a parameter and that the receiver has a command for (`volume`,
  `repeat`, `shuffle`, `select_source`, `select_sound_mode`) stay an error (400): the button is
  set up wrong, and the user of the Remote can fix it.
- The commands of the media player do not change. A media player command without a parameter
  that it needs stays an error (400) of the integration library.

The compare also gave tests, doc fixes and lint rules that change no behavior. They are listed
in tasks.md. One of them has a spec delta: the guided test with a real Remote gets a step that
finds out if the Remote takes a changed feature of an entity that is not added again. The answer
(tasks.md, 4.1) changes the text of two requirements: the Remote takes the new features of the
media player, and the entities are still added again for new UI pages and simple commands.

Integration API messages: `entity_command` (`send_cmd`, `send_cmd_sequence` and the hold of the
remote entity). No new message and no new entity feature.

Receiver commands: none. The five names send nothing before and after the change.

No change to `config.json`. No new dependency.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `remote-entity`: the command names `join`, `set_group`, `group_volume`, `seek` and `play_media`
  are answered OK.
- `manual-remote-test`: the step for a changed feature without adding the entity again.
- `receiver-lifecycle`: after a change of the receiver values, the Remote takes the new features
  of the media player; the entities are added again only for new UI pages and simple commands.
- `media-player`: the requirement for the HEOS features does not say that the Remote keeps the
  features of an entity.

## Impact

- Driver: `src/entities/media_player.rs` (`named`, `NO_COMMAND_WITH_PARAMETER`).
- Tests: `src/entities/command/tests.rs`.
- Docs: `CHANGELOG.md`, `README.md`, `docs/ARCHITECTURE.md`. No new ADR (see adr.md).
- Users: a button with one of the five names shows no error on the Remote. The log has the
  reason at debug level.
