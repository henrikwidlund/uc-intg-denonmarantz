# Tasks

## 1. Entity and parse

- [x] 1.1 `media_player::entity(cfg, press_and_hold)` adds the feature after the feature list. Tests: the feature follows the switch and is the last feature; the rest of the definition is the same.
- [x] 1.2 `media_player::parse_held`: a hold maps to the run of its tap with `hold_pace`, a release to the end of the runs, another command is given back. Tests: held volume, cursor, level step and a command that runs once; a release for each reason; a refused hold equals the refusal of its tap; a property test "the hold of any name equals its tap"; the plain parse answers `Hold` and `Release` as before.
- [x] 1.3 `EntityCommand`: a variant for a media player command of an entity with press-and-hold; `parse`, `kind` and the log name cover it.

## 2. Handler and entity set (depends on 1)

- [x] 2.1 `MediaPlayerHandler` has the flag; `add_entities` and `sync` pass it, also at the redefine for a new name. Tests: `the_remote_entity_gets_press_and_hold_from_the_switch` and `the_manager_passes_press_and_hold_to_the_remote_entity` also check the media player.
- [x] 2.2 Handler tests, flag on: a hold and its release reach the actor; a refused hold is not sent and its release is; `stop_send` with nothing held gets OK and the actor gets nothing; a media player hold while a remote entity button is held gives the release before the hold; `on` with `press: true` and a command with `press: true` and one more parameter are normal commands.
- [x] 2.3 Handler tests, flag off: `press: true` is a tap; `stop_send` gets 501 and does not reach the actor.
- [x] 2.4 Break the code once for each new test group and see a test fail.
- [x] 2.5 The start log line says that press-and-hold is on, without an entity.
- [x] 2.6 Actor test `a_held_media_player_button_repeats_until_the_release` in `src/device/actor/command_tests.rs`: a media player hold of `volume_down` repeats, and its release ends the repeat.

## 3. Test tool

- [x] 3.1 `tools/remote-sim`: the `hold` check runs for the remote entity and then for the media player; README.

## 4. Docs

- [x] 4.1 `README.md` "Press-and-hold": both entities; a held command that runs once can run twice with older firmware; a hold of one entity ends the hold of the other.
- [x] 4.2 `docs/ARCHITECTURE.md`, and each comment that names only the remote entity for press-and-hold.
- [x] 4.3 `CHANGELOG.md` under `## [Unreleased]`, "Added".
- [x] 4.4 ADR 0059 and its row in `docs/adr/README.md`.

## 5. Verification

- [x] 5.1 The checks of the project context.
- [x] 5.2 `tools/remote-sim` with a real receiver and `UC_PRESS_AND_HOLD=1`: the `hold` check. Ask first.

## 6. Archive

- [x] 6.1 At the archive: the Purpose of `openspec/specs/press-and-hold/spec.md` names the media player.
