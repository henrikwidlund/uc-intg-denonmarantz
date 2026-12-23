# Tasks

## 1. Kinds and switches

- [x] 1.1 Add the 15 switch kinds and the 10 number kinds in `src/entities/mod.rs`. Test: `the_sound_switches_and_numbers_have_their_ids_and_names`.
- [x] 1.2 `src/entities/switch.rs`: name, query, value and setter of each new switch; the subwoofer rule for both forms. Tests: `the_sound_switches_show_the_value_of_the_receiver`, `the_switches_send_their_commands`, `a_value_that_the_receiver_does_not_answer_gives_no_switch_and_no_number`, `the_subwoofer_switch_sends_the_form_that_the_receiver_reported`.

## 2. Numbers (depends on 1)

- [x] 2.1 `src/entities/number.rs`: range, step and unit per kind, counted in steps. Bass and treble keep their tests. Tests: `each_definition_has_its_range_step_and_unit`, `each_number_reads_its_value_of_the_receiver`, `a_half_db_number_rounds_to_half_a_db_and_stays_in_the_range`, `a_whole_number_rounds_and_stays_in_its_own_range`, `one_step_of_a_half_db_number_does_not_use_the_level`, `the_sound_numbers_show_the_value_of_the_receiver`.
- [x] 2.2 The setters and the up and down steps of each new number. Tests: `the_sound_numbers_send_their_values`, `a_larger_step_of_a_sound_number_with_an_unknown_value_sends_nothing`.
- [x] 2.3 Level adjust first, only when the receiver reported it off. Tests: `a_level_turns_its_level_adjust_on_only_when_it_is_reported_off`, `a_level_with_an_unknown_level_adjust_sends_only_the_change`, `a_level_change_turns_its_level_adjust_on_only_when_it_is_reported_off`.
- [x] 2.4 A value outside the listed range is blocked. Tests: `a_value_outside_the_range_of_the_receiver_is_blocked`, `a_value_outside_the_range_that_the_receiver_lists_sends_nothing`.
- [x] 2.5 Standby: new cases in `nothing_is_sent_while_the_receiver_is_off`.

## 3. Reads and availability (depends on 1 and 2)

- [x] 3.1 `EXTRA_QUERIES` in `src/device/discovery.rs`: center level, dialog control, LFE level, bass sync. Test: `the_value_of_each_switch_and_number_is_asked_after_the_connect`.
- [x] 3.2 Telnet only. Test: `the_sound_switches_and_numbers_come_with_telnet_only`; the HTTP tests in `src/entities/mod.rs` pass without a change.
- [x] 3.3 Golden files: `UPDATE_GOLDEN=1`, then `definitions_match_the_golden_definitions`.
- [x] 3.4 Each new test fails when the code it covers is broken.

## 4. The reported subwoofers (depends on 2 and 3)

- [x] 4.1 `src/config_store.rs`: the optional value `reported_subwoofers`, read, written, kept as a learned value and taken from the actor. Tests: `a_file_without_the_reported_subwoofers_loads`, `the_reported_subwoofers_are_stored_and_read_back`, `the_reported_subwoofers_only_grow`, `a_higher_reported_subwoofer_is_kept_as_a_learned_value`, `a_configuration_that_kept_the_learned_values_lacks_none`, `a_found_higher_subwoofer_is_taken_and_changes_the_entities`, `every_field_survives_a_round_trip`, `keep_stored_takes_what_the_setup_does_not_read`, `a_found_higher_subwoofer_changes_the_entities`.
- [x] 4.2 `src/device/actor/config.rs`, `state.rs`: the actor stores a higher reported subwoofer. Test: `a_higher_reported_subwoofer_is_saved`.
- [x] 4.3 `src/entities/number.rs`: the level numbers of subwoofer 2 to 4 need the stored value. Test: `a_subwoofer_level_number_needs_a_reported_subwoofer`; golden files.
- [x] 4.4 `src/driver/manager.rs`: `updated` keeps the learned values (reported subwoofer, reported quick select, newer probe) of the receiver in memory when the stored configuration lacks them, and `store_learned` writes them to the store. Tests: `a_store_change_with_lower_learned_values_keeps_them`, `a_store_change_that_lacks_nothing_is_not_stored_again`, `a_store_change_keeps_the_newer_probe_result`, `a_removed_receiver_that_is_added_again_has_no_old_learned_values`.

## 5. Test tool and docs

- [x] 5.1 `tools/remote-sim/src/oracle.rs`: the new switches in the table of expected values.
- [x] 5.2 `tools/remote-sim`: the check `sound_number_steps` (LFE level and audio delay: one step down and back, up first only at the lowest value, saved to the restore file first; a number whose driver value differs from the value that the receiver reports gets no command and the check fails) and its README text. Tests: `a_sound_number_steps_down_first_unless_it_is_at_the_bottom`, `a_step_of_a_sound_number_must_go_the_right_way`, `a_sound_number_is_changed_only_from_the_value_of_the_receiver`, `any_of_leaves_out_a_query_that_is_not_in_the_list`.
- [x] 5.3 `README.md`: the entity lists, the commands that are not sent and `reported_subwoofers` in "Values in config.json"; `docs/ARCHITECTURE.md`.
- [x] 5.4 `CHANGELOG.md` under `## [Unreleased]`, "Added" and "Fixed".
- [x] 5.5 Spec deltas: `switch-entities`, `number-entities`, `command-execution`, `configuration-store`, `receiver-lifecycle`, `setup-flow`, `remote-simulator`, `test-conventions`.
- [x] 5.6 `tools/manual_test.sh`: the prompt with the entity counts.

## 6. State groups (ADR 0058)

- [x] 6.1 `src/device/state.rs`: the group `Dirty::LFC` for `Setting::Lfc`. `src/entities/switch.rs` and `src/entities/number.rs`: the group of each new kind in `groups`.
- [x] 6.2 `src/entities/group_tests.rs`: a telnet line for each new entity, the group `LFC`, and a configuration with all four subwoofer level numbers. Tests: `the_lines_mark_every_group`, `every_entity_has_a_group`, `group_sends_give_the_same_values_as_sends_of_all_entities`.
- [x] 6.3 `src/entities/alloc_tests.rs`: the byte limit of `alloc_update_path` for the new entities, and the new test `alloc_sound_settings_update`. Spec delta `test-conventions`.

## 7. Verification

- [x] 7.1 The checks of the project context.
- [ ] 7.2 `tools/remote-sim` with a real receiver. Ask first: `sound_number_steps` changes the LFE level and the audio delay of the receiver and sets them back. Check that the new entities are listed, whether the test receiver answers `PSSWR ?` (if it answers neither `PSSWR ?` nor `CVSW`, the Subwoofer switch stays `UNKNOWN`: note it), that the new switches show the values of the receiver, that `config.json` has `reported_subwoofers` when the receiver reports a subwoofer level, that `config.json` has `answered_queries` with the queries that the receiver answered and the receiver has their numbers, that the start does not end later than before this change, and that `sound_number_steps` passes; note the measured audio delay step.

## 8. The answered queries (after the first device test)

- [x] 8.1 `src/config_store.rs`: the optional list `answered_queries`, read, written, kept as a learned value and taken from the actor and from a probe result (`ProbeResult::answered_late`); the rule `lacks_answer`. Tests: `a_file_without_the_answered_queries_loads`, `the_answered_queries_are_stored_and_read_back`, `the_answered_queries_only_grow`, `the_answered_queries_are_kept_as_a_learned_value`, `every_field_survives_a_round_trip`, `keep_stored_takes_what_the_setup_does_not_read`, `a_store_change_with_lower_learned_values_keeps_them`.
- [x] 8.2 `src/device/discovery.rs`: the four queries are `LATE_QUERIES`, not extra values; `read_late_values` asks them once after the start, without the values that the stored probe found absent. `src/device/actor/config.rs`, `state.rs`: the actor stores a query whose value the receiver reported. Tests: `the_late_values_are_asked_once_after_the_start`, `an_answer_to_a_late_value_is_saved`, `a_late_value_that_the_probe_found_absent_is_not_asked`, `a_telnet_link_that_opens_again_does_not_ask_the_late_values`, `http_mode_does_not_ask_the_late_values`.
- [x] 8.3 `src/entities/number.rs`: the center level, dialog control, LFE level and bass sync numbers need the stored answer. Test: `a_number_of_a_late_value_needs_an_answer_of_the_receiver`.
- [x] 8.4 Docs and spec deltas: `number-entities`, `configuration-store`, `receiver-lifecycle`, `receiver-reads`, `setup-flow`; `README.md`, `docs/ARCHITECTURE.md`, `CHANGELOG.md`.
- [x] 8.5 `src/device/mod.rs`, `src/device/actor/state.rs`, `src/driver/link.rs`, `src/entities/number.rs`: the mark `keep_late` of a send; a number of the four keeps its known value while a connection has no value for it and the entities are available, also in standby. Tests: `a_late_number_without_a_value_keeps_the_known_value`, `a_send_without_a_late_value_has_the_keep_mark`, `a_send_in_standby_has_the_keep_mark`, `a_late_value_that_the_receiver_does_not_offer_is_not_asked`. Spec deltas `number-entities`, `entity-state`. ADR 0060.
