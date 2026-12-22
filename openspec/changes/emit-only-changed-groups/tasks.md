# Tasks

The phases depend on each other in this order (1 → 2 → 3). They share types, so they are not
split into parallel worktrees.

## 1. The dirty set

- [x] 1.1 `src/device/state.rs` (new), declared in `src/device/mod.rs`: `Dirty(u32)` with the groups of design decision 1, `NONE`, `ALL`, `any`, `or`, `is_empty`, `BitOr`, `BitOrAssign`. Tests: `any_is_true_for_a_shared_group`, `all_has_every_group`.
- [x] 1.2 `Dirty::of(setting, zone)`: the table of design decision 2, with the 33 settings without an entity by name and `ALL` in the `_` arm. Tests: `main_zone_power_marks_all`, `a_zone_2_change_marks_nothing`, `a_setting_without_an_entity_marks_nothing`.

## 2. The entities (needs 1)

- [x] 2.1 `src/entities/select.rs`, `sensor.rs`, `switch.rs`, `number.rs`: `groups(kind)`, and `list_groups(kind)` for the selects. Test: `every_entity_has_a_group` in `src/entities/group_tests.rs`.
- [x] 2.2 `src/entities/media_player.rs`: `change(view, dirty)` with the four parts of design decision 4. `level_attributes` is its first part. Tests in `src/entities/group_tests.rs`: `a_volume_change_has_only_the_levels`, `a_title_change_has_no_lists`, `a_list_change_has_its_list`.
- [x] 2.3 `src/entities/select.rs`: `change(view, kind, dirty)`: the options only for `list_groups(kind)`, which includes `POWER`. `current(view, kind)` gives the current option without the options. Test: `the_options_of_a_select_go_out_only_with_their_list_group`.
- [x] 2.4 `src/entities/mod.rs`: `change(view, kind, dirty) -> Option<Change>`. `attributes` stays for the tests and for the full build that the table test compares with. `current_attributes` of this file goes away.
- [x] 2.5 Table test in `src/entities/group_tests.rs` (design decision 8): `group_sends_give_the_same_values_as_sends_of_all_entities` and `the_lines_mark_every_group`. One row of each table was broken once: the tests failed.

## 3. The actor (needs 2)

- [x] 3.1 `src/device/actor/mod.rs`: the field `dirty: Dirty` in place of `dirty_full`, `dirty_part`, `dirty_labels`; the fields `start_wait` and `heos_wait` in place of `first_emit`.
- [x] 3.2 `entities::shows(kind, dirty)` is the group check of `entities::change`; the build of the actor calls it before `EntityKind::has`. `src/device/actor/state.rs`: `emit`, `flush_emit`, `schedule_emit`, `schedule_emit_for` and the build use `Dirty` and `entities::change`; `Vec::with_capacity`; no event for an empty build. `setting_parts`, `PART_*`, `part_bit`, `has_many_options`, `build_changes`, `START_PENDING` and `HEOS_PENDING` go away.
- [x] 3.3 `src/device/actor/heos_player.rs`, `connect.rs`, `config.rs`: `Dirty::PLAYER`, `Dirty::ALL` and the two `bool` fields. `config_changed` in `config.rs` sends all entities after a configuration change of the actor that can change the entities (new receiver values, new missing sources); `probe.rs` uses it for a stored probe. Tests: `a_stored_probe_sends_all_entities`, `new_receiver_values_send_all_entities`.
- [x] 3.4 Actor test in `state_tests.rs`: `a_change_sends_only_the_entities_that_show_it` (a dimmer change, a volume change with the kind order, a channel level change that sends nothing). The three table tests at the end of `src/device/actor/state.rs` go away: the table test of 2.5 covers them. Two tests in `heos_player_tests.rs` used a tone control change to get a send of the media player; they use a sound mode change. The code was broken once per new test.
- [x] 3.5 `src/driver/link.rs`, `src/device/mod.rs`, `src/device/actor/mod.rs`: `DeviceMsg::SendAll`. The link sends it after each change of the entities; the actor sends all entities. Tests: `an_entity_added_back_gets_no_old_value` (link), `send_all_sends_all_entities` (actor).

## 4. Allocation limits and docs

- [x] 4.1 `src/entities/alloc_tests.rs`: build through `entities::change`; new tests `alloc_title_update`, `alloc_setting_update`, `alloc_signal_update`, `alloc_hidden_setting_update` (exactly 0); measured limits for all, as in design decision 9. The measured values are in the table of `design.md`.
- [x] 4.2 `docs/adr/0058-entities-are-built-from-dirty-groups.md` and its row in `docs/adr/README.md` are part of this change. `docs/ARCHITECTURE.md`, "State changes", describes the groups.
- [x] 4.3 No `CHANGELOG.md` entry: no user notices the change.

## 5. Checks

- [x] 5.1 Full review rounds by fresh review agents until one finds nothing new.
- [x] 5.2 The checks of `README.md`, "Development", once: fmt, the comment wrap, clippy (default, `--no-default-features`, `--features sensitive-logs`), docs, the license list, the SPDX lines, the release notes check, the tests, the checks of `tools/remote-sim`, the minimum supported Rust version, coverage, `openspec validate --changes --strict` and `--specs --strict`.

## 6. Device tests (ask first)

- [x] 6.1 `tools/remote-sim` with a real receiver, run by the maintainer: the steps that change the volume, the mute, the dimmer, the source and the sound mode, a standby and wake-up, and HEOS playback with a title change. The volume rules of `tools/remote-sim/README.md` hold. Run of 2026-12-22 on `af2d1a4`: the group sends passed; the HEOS check was not run.
- [ ] 6.2 A real Remote test with `tools/manual_test.sh`, as the last step, with the whole batch.
