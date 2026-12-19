# Tasks

Backfill: every task is done in the code at commit `c1cbe4b`. Each task names the files that
implement it, the commits that built it, and how it is verified. Most of the entity code came
with the first commit `5b8f07c` and was moved onto the `ucr-integration` entity kinds in
`79bc8bf` (PR #17). Groups 2 to 6 depend on group 1.

## 1. Entity set

- [x] 1.1 Entity kinds, ids, names and kind order: `src/entities/mod.rs` (`SelectKind`, `SensorKind`, `SwitchKind`, `NumberKind`, `EntityKind::every`, `write_entity_id`, `entity_name`); commits `5b8f07c`, `79bc8bf`, `db0702b` (MAC address key); verified by the unit tests in `src/entities/mod.rs` (ids, counts of the Python integration, each kind once)
- [x] 1.2 Only what the receiver has: `available` in `src/entities/select.rs`, `sensor.rs`, `switch.rs`, `number.rs`; `supported` in `src/entities/simple_commands.rs`; `pages_for` in `src/entities/remote.rs`; commits `ddd2bac`, `dd23ac7`, `0b24eae`, `a774a43`, `1c81203`; verified by the unit tests in `src/entities/mod.rs` and `src/entities/simple_commands.rs` and the remote-sim check `entities`
- [x] 1.3 Add, remove and redefine on a configuration change: `src/driver/entity_set.rs` (`add_entities`, `sync`); commit `79bc8bf`; verified by the tests in `src/driver/entity_set.rs` and `src/driver/link.rs` (`an_entity_added_later_gets_the_known_attributes`, `an_entity_added_back_gets_no_old_value`) and the remote-sim check `http_mode`
- [x] 1.4 Kind order of adds and changes: `EntityKind::every`, `add_entities`, `build_changes` in `src/device/actor/state.rs`; commits `1f99b68` (the global order before the port), `79bc8bf`
- [x] 1.5 Golden files of the definitions: `src/entities/golden/*.json`, compared in `src/entities/output_tests.rs`

## 2. Media player

- [x] 2.1 Features, volume scale and attributes: `src/entities/media_player.rs` (`entity`, `level`, `receiver_volume`, `attributes`); commits `5b8f07c`, `ddd2bac` (volume capped at the listed scale), `79bc8bf`, `a525799` (the source name as the title when no title is known); verified by the unit tests in `src/entities/media_player.rs` and `src/entities/output_tests.rs`
- [x] 2.2 Command parse and simple text: `named`, `parse`, `simple_text` in `src/entities/media_player.rs`; `src/entities/command/mod.rs`; commits `79bc8bf`, `c8fd7b4`, `5d2f968` (answer OK); verified by `src/entities/command/tests.rs`
- [x] 2.3 Commands on the receiver: `action_run`, `volume_steps` in `src/device/commands.rs`; commit `20e5cb4` (volume step option); verified by the tests in `src/device/commands.rs` and `src/device/actor/command_tests.rs` (`a_pause_by_the_remote_entity_shows_paused`), and the remote-sim checks `volume`, `volume_step`, `mute`, `source`, `sound_mode`, `media_keys`

## 3. Remote entity

- [x] 3.1 Simple commands, pages and buttons: `src/entities/remote.rs` (`entity`, `pages_for`), `resources/commands.tsv`, `resources/remote_ui.json`; commits `5b8f07c`, `79bc8bf`; verified by `src/entities/remote.rs`, `src/entities/output_tests.rs` and the remote-sim check `remote_ui`
- [x] 3.2 Typed library calls: `src/entities/simple_commands/typed.rs` and `typed/group_a.rs` to `group_d.rs`; commits `f30c1ea`, `542d4b1`, `6affb96`; verified by `src/entities/simple_commands/typed.rs` (`every_command_has_a_typed_call_or_a_toggle`, `every_typed_command_sends_the_text_of_the_table_on_denon`, `..._on_marantz`) and the remote-sim checks `remote_commands`, `simple_commands`, `settings_restore`
- [x] 3.3 Runs, limits and ends: `parse`, `send_sequence`, `limit_repeat`, `limit_delay` in `src/entities/remote.rs`; `run_steps` in `src/device/commands.rs`; commit `79bc8bf`; verified by `src/entities/command/tests.rs`, `src/device/commands.rs` and `src/driver/handlers/tests.rs` (`without_press_and_hold_a_held_button_is_a_tap`)

## 4. Press-and-hold

- [x] 4.1 Switch, repeat set and pace: `src/configuration.rs` (`UC_PRESS_AND_HOLD`), `hold_pace` and `parse_held` in `src/entities/remote.rs`, `is_level_step` in `src/entities/simple_commands.rs`, `repeat_action` and `repeat_pace` in `src/device/commands.rs`; commits `b9b1bc0`, `59cdc04`, `c1cbe4b` (the start of a hold is refused while too many commands wait); verified by `src/configuration.rs`, `src/entities/simple_commands.rs` (the level steps), `src/device/commands.rs`, `src/driver/handlers/tests.rs` (`press_and_hold_commands_go_to_the_actor`), `src/device/actor/command_tests.rs` (`a_full_queue_refuses_a_command_until_the_waiting_ones_are_sent`), and the remote-sim check `hold` (run with `--only hold`)
- [x] 4.2 `CHANGELOG.md` entry under `[Unreleased]` / Added

## 5. Selects and sensors

- [x] 5.1 Selects: `src/entities/select.rs` (`choices`, `select_option`, `parse`); commits `5b8f07c`, `0b24eae` (preset and favorite names), `1c81203`, `9b29ae0` (quick selects), `79bc8bf` (sound mode groups, `cycle`); verified by `src/entities/select.rs`, `src/entities/output_tests.rs` and the remote-sim checks `selects`, `select_sweep`
- [x] 5.2 Sensors: `src/entities/sensor.rs` (`entity`, `value`); commits `5b8f07c`, `ddd2bac`, `6affb96`; verified by `src/entities/sensor.rs`, `src/entities/output_tests.rs` and the remote-sim checks `values`, `signal`

## 6. Switches and numbers

- [x] 6.1 Switches: `src/entities/switch.rs` (`available`, `attributes`, `target`, `command`); verified by `src/entities/switch.rs` and the remote-sim check `extra_entities`
- [x] 6.2 Numbers: `src/entities/number.rs` (`entity`, `change`, `command`); verified by `src/entities/number.rs` and the remote-sim check `extra_entities`

## 7. Records

- [x] 7.1 ADRs 0024 to 0028 and 0045 in `docs/adr/`
- [x] 7.2 `openspec validate --changes --strict` passes for this change

## Workflow follow-up

- The change is archived on the adoption day, 2026-12-19, because the behavior it records is
  already on `main`.
