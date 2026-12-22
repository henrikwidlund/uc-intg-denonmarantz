# Proposal

## Why

A user holds a volume or cursor button to change a value in one move. With `UC_PRESS_AND_HOLD`
the remote entity repeats a held command until the release, but the media player does not: the
Remote sends a held media player button as repeated taps. The volume buttons of an activity
usually go to the media player, so most users do not get the hold. The integration library and
Integration API 0.22 have press-and-hold for the media player.

## What Changes

- With `UC_PRESS_AND_HOLD`, the media player has the feature `press_and_hold`, as the remote
  entity has. One switch for both entities; off by default.
- A held media player command runs as the same command does on the remote entity: volume up and
  down, the cursor keys and the level steps repeat at the measured pace, every other command is
  sent once at the hold. The release ends the repeat.
- A held command that is refused as a tap gets the same answer as a hold, and nothing is sent.
- With the switch on, the library answers a `stop_send` for the media player with OK when it
  matches no hold; the driver does not get it. With the switch off it stays 501.
- The start log line says that press-and-hold is on, without an entity.
- `tools/remote-sim`: the `hold` check holds `volume_down` on the remote entity and then on the
  media player.

Integration API messages: `entity_command` of the media player with `press: true` and
`stop_send`; no new message. Entity features: `press_and_hold` of the media player, only with
`UC_PRESS_AND_HOLD`. Receiver commands: none new; the held commands are the ones their taps
send (state changing: volume up and down, level steps, cursor keys and every other media
player command). No change to `config.json`. No new dependencies.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `press-and-hold`: "Press-and-hold is off by default" covers the media player; new requirement
  "A held media player command runs as on the remote entity".
- `press-and-hold`: "A hold ends at the release and at other events": a `stop_send` for the
  media player that matches no hold of the media player does nothing.
- `media-player`: "A command name of the remote entity is not sent as text": the answer to
  `stop_send` depends on the switch.
- `driver-runtime`: "Press-and-hold is read once at the start": the switch is for the remote
  entity and the media player, and the log line names no entity.

## Impact

- `src/entities/media_player.rs` (`entity`, `parse_held`), `src/entities/command/mod.rs`
  (`EntityCommand`), `src/driver/handlers.rs` (`MediaPlayerHandler`),
  `src/driver/entity_set.rs`, `src/main.rs` (log line).
- Comments only: `src/entities/remote.rs`, `src/configuration.rs`, `src/driver/manager.rs`,
  `src/device/commands.rs`.
- Tests: `src/entities/media_player.rs`, `src/entities/command/tests.rs`,
  `src/driver/handlers/tests.rs`, `src/driver/entity_set.rs`, `src/driver/manager/tests.rs`,
  `src/device/actor/command_tests.rs`, `src/entities/mod.rs` (test helper).
- `tools/remote-sim/src/checks.rs` (`hold`), `tools/remote-sim/README.md`,
  `tools/manual_test.sh` (text of the log line).
- `README.md`, `docs/ARCHITECTURE.md`, `CHANGELOG.md`, `docs/adr/0059-*.md`,
  `docs/adr/README.md`.
