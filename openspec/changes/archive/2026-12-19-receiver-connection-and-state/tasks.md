# Tasks

Backfill: every task below was done before this change, at or before commit `c1cbe4b`. Each
task names the files that implement it, how it is verified and, where known, the commits that
built it.
Groups 1 to 6 are one per capability. Group 7 holds the specs and ADRs of this change.

## 1. Receiver connection

- [x] 1.1 Connect only receivers that a Remote uses; a command connects too: `src/driver/link.rs` (`DeviceLink::run`, `wake`), `src/device/actor/connect.rs` (`start_connect`, `connect_for_command`); commits `24f4c24`, `98947c6`, PR #17. Tests: `link.rs` `a_wake_connects_and_standby_disconnects`, `a_fast_wake_and_standby_does_not_connect`; `connect_tests.rs` `a_disconnect_ends_the_retries_of_a_receiver_that_only_a_command_connected`. remote-sim: `unused_receiver`, `standby`, `quick_wake`
- [x] 1.2 Reconnect wait of the `ucr-integration` retry policy, new count of tries, fail at once during the tries, retry at once after a connect request during a running connect: `schedule_reconnect`, `reconnect_wait`, `connect_failed`, `start_connect_for_remote`, `running_connect` in `src/device/actor/connect.rs`; commit `7925099`. Tests: `connect_tests.rs` `reconnect_waits_follow_the_retry_policy`, `the_first_reconnect_wait_is_half_a_second`, `the_reconnect_wait_counts_from_the_start_of_the_failed_connect`, `a_connect_that_works_starts_a_new_count_of_attempts`, `a_connect_asked_during_a_connect_retries_at_once`, `a_connect_asked_during_a_retry_lets_commands_wait`; `command_tests.rs` `a_command_waits_longer_than_the_retry_time_for_the_first_connect`. remote-sim: `unreachable`
- [x] 1.3 Connect with stored values, lookup by address, host name and ids: `connect_avr`, `look_up`, `identify_by_name` in `src/device/actor/connect.rs`. Tests: `connect_tests.rs` `a_failed_connect_with_the_stored_values_looks_the_receiver_up_at_once`, `a_receiver_with_a_new_address_is_found_by_its_serial_number`, `the_host_name_is_resolved_when_the_stored_address_fails`, `another_receiver_at_the_stored_address_is_looked_up`. remote-sim: `address_lookup`
- [x] 1.4 Restart a slow start, short timeouts, fast tries after a network error: `src/device/discovery.rs:23-52`, `Stall`, `ConnectTimes`, `retry`; commits `aa34069`, `eb28801`, `f9301a0`. Tests: `connect_tests.rs` `a_stalled_start_is_started_again`, `a_stalled_connect_is_started_again_four_times_at_most`, `a_connect_without_a_short_last_time_has_no_limit`, `a_slow_connect_does_not_raise_the_limit_of_the_next_one`
- [x] 1.5 Telnet keep-alive and HTTP reads while telnet is down; 3 failed reads connect again at once; telnet opened again after a start without it: `telnet_config` and `keep_telnet` in `src/device/discovery.rs`, `link_changed` in `src/device/actor/connect.rs`, `poll_read_done` in `src/device/actor/state.rs`. Tests: `connect_tests.rs` `a_lost_telnet_connection_is_read_over_http_and_read_again_when_it_is_back`, `failed_reads_connect_again_at_once`, `telnet_opens_when_the_port_answers_after_the_start`, `standby_stops_the_telnet_tries`; `state_tests.rs` `a_telnet_connection_starts_the_count_of_failed_reads_again`
- [x] 1.6 Connection status on the Remote, the 2 s disconnect wait: `connection` in `src/driver/link.rs`, `disconnect` in `src/device/actor/connect.rs`. Tests: `link.rs` `connection_maps_each_status`, `a_requested_disconnect_keeps_the_states`, `a_failed_wanted_connect_makes_the_entities_unavailable`; `command_tests.rs` `a_command_sent_before_standby_reaches_the_receiver`
- [x] 1.7 Web interface port: `forget_web_interface_port` and `note_http_reads` in `src/device/actor/config.rs`, `web_unreachable` in `src/device/actor/connect.rs`. Tests: `config_tests.rs` `the_web_interface_port_is_saved`, `a_stored_web_interface_port_that_does_not_answer_is_looked_up_again`. remote-sim: `config_file`
- [x] 1.8 Connect again at once with the status `Connecting` for a setup change, new receiver values, an unreachable web interface port and failed reads: `reconnect_now` in `src/device/actor/connect.rs`, `info_changed` in `src/device/actor/config.rs`; commit `7925099`. Tests: `connect_tests.rs` `a_connect_at_once_keeps_the_entity_state`, `the_end_of_a_connect_at_once_decides_what_the_entities_show`, `a_setup_change_connects_again_without_unavailable_entities`

## 2. Receiver reads

- [x] 2.1 Extra values and values of older receivers, only listed features: `EXTRA_QUERIES`, `OLDER_QUERIES`, `read_extra_values` in `src/device/discovery.rs`; commits `ddd2bac`, `569816f`. Tests: `state_tests.rs` `the_values_of_older_receivers_are_read_only_on_older_receivers`, `queries_of_features_that_the_receiver_does_not_list_are_not_sent`
- [x] 2.2 Reads of the start tried again: `read_missing_pages` in `src/device/discovery.rs`; commit `74dfa02`. Tests: `state_tests.rs` `queries_that_the_receiver_does_not_answer_are_asked_for_again_once`
- [x] 2.3 Values that depend on a change, read only while telnet is open: `schedule_reload`, `reload_again` in `src/device/actor/state.rs`. Tests: `state_tests.rs` `a_new_speaker_preset_reads_the_dirac_slots_and_the_values_that_depend_on_it`, `a_query_of_a_read_after_a_change_that_gets_no_answer_is_asked_once_more`
- [x] 2.4 Signal check and HTTP mode reads: `signal_every`, `poll_signal`, `poll_http` in `src/device/actor/state.rs`. Tests: `state_tests.rs` `the_signal_timer_reads_over_http_while_telnet_is_down`, `a_signal_time_of_0_reads_only_appcommand0300_in_http_mode`; `state.rs` `the_signal_timer_is_a_multiple_of_the_http_poll`. remote-sim: `http_mode`, `signal`
- [x] 2.5 Missing pages, missing web interface and absent signal values stored: `note_http_reads`, `signal_marks_changed` in `src/device/actor/config.rs`, `FailedPages` in `src/device/actor/connect.rs`. Tests: `config_tests.rs`
- [x] 2.6 Preset and favorite names once per telnet connection: `ask_names`, `save_names` in `src/device/actor/config.rs`. Tests: `config_tests.rs` `names_are_asked_only_while_they_are_used_and_then_stored`
- [x] 2.7 One HTTP read and the extra values again when telnet opens again: `relink_refresh`, `link_changed` in `src/device/actor/connect.rs`. Tests: `connect_tests.rs` `a_lost_telnet_connection_is_read_over_http_and_read_again_when_it_is_back`

## 3. Command execution

- [x] 3.1 Parse, queue and answer at once; 503 for a stopped actor: `src/driver/handlers.rs`, `src/errors.rs:66-85`; commits `bd42ae6`, PR #17. Tests: `handlers/tests.rs` `a_refused_command_is_not_sent`, `a_command_for_a_stopped_actor_is_refused`; `errors.rs` tests
- [x] 3.2 OK for refusals the user can send again; commands that are not sent: `ServiceError::answers_ok`, `sent` in `src/device/actor/command.rs`; commit `5d2f968`. Tests: `command_tests.rs` `a_command_that_the_state_of_the_receiver_does_not_allow_is_blocked`; `src/device/command_tests.rs` `an_unknown_option_is_refused_and_nothing_is_sent`, `a_switch_toggle_with_an_unknown_state_sends_nothing`
- [x] 3.3 Deadline, order, commands before the end of the start: `COMMAND_LIMIT` (`src/device/mod.rs:32`), `wait_turn`, `answer_by`, `target` in `src/device/actor/command.rs`, `action_without_state` in `src/device/commands.rs`. Tests: `command_tests.rs` `a_command_that_does_not_read_the_state_is_sent_before_the_start_ends`, `a_command_after_one_that_waits_for_the_state_waits_too`, `a_late_send_ends_after_its_timeout_and_holds_the_command_lock_until_then`
- [x] 3.4 Send once more: `send_to`, `send_again` in `src/device/actor/command.rs`. Tests: `command_tests.rs` `a_command_dropped_by_a_closed_telnet_connection_is_sent_again_over_http`, `a_command_is_not_sent_again_after_a_disconnect`, `a_command_is_not_sent_again_without_time_left`
- [x] 3.5 HEOS commands: `heos_run`, `HEOS_COMMAND_LIMIT` in `src/device/commands.rs:480-520`, `Link::done` in `src/device/heos.rs`. Tests: `heos_player_tests.rs` `repeat_and_shuffle_go_to_heos_until_their_deadline`, `a_heos_command_without_an_answer_does_not_hold_up_the_receiver_commands`; `heos.rs` tests
- [x] 3.6 At most 8 waiting commands: `MAX_WAITING_CMDS`, `queue_full` in `src/device/actor/command.rs`; commit `c1cbe4b`. Tests: `command_tests.rs` `a_full_queue_refuses_a_command_until_the_waiting_ones_are_sent`; `heos_player_tests.rs` `a_heos_command_is_sent_while_the_queue_is_full`

## 4. Entity state

- [x] 4.1 Change collection and partial sends: `EMIT_DELAY`, `arm_emit`, `flush_emit` in `src/device/actor/state.rs`. Tests: `state.rs` `a_partial_send_has_all_the_entities_that_the_change_changes`; `state_tests.rs` `a_volume_or_mute_change_sends_only_these_attributes_of_the_media_player`
- [x] 4.2 Known values while the start answers, a title equal to the source as not known: `start_first_emit`, `start_pending`, `start_answered` in `src/device/actor/state.rs`, `apply` in `src/driver/link.rs`, `Attributes::keep_known` in `src/entities/`; commits `632f470`, `012ac03`, `a525799`. Tests: `entities/mod.rs` `keep_known_takes_the_source_name_as_no_title`; `connect_tests.rs` `a_connection_after_a_disconnect_marks_its_states_until_the_start_answers`, `the_states_are_not_marked_after_the_time_limit_of_the_start_answers`; `link.rs` `a_marked_change_keeps_the_known_values`, `a_marked_change_to_unavailable_replaces_the_value`
- [x] 4.3 First send waits for HEOS; play state held after a wake-up: `heos_pending`, `check_heos_wait` in `src/device/actor/heos_player.rs`, `View::play_state_pending` in `src/entities/mod.rs`. Tests: `heos_player_tests.rs` `the_first_states_of_a_connection_have_what_heos_plays`, `the_first_states_of_a_connection_come_at_the_time_limit_without_heos`, `a_wake_up_on_a_network_source_sends_no_state_until_heos_or_the_end_of_the_start`
- [x] 4.4 Only changed attributes, unknown volume left out, connected hold, removed kinds forgotten: `apply`, `CONNECTED_HOLD`, `replay` in `src/driver/link.rs`. Tests: `link.rs` `a_value_equal_to_the_known_one_is_left_out`, `attributes_without_volume_keep_the_known_volume`, `connected_waits_for_the_next_changes`, `an_entity_added_back_gets_no_old_value`. remote-sim: `remote_wake`, `values`

## 5. HEOS

- [x] 5.1 HEOS by `CommApiVers`, media info, transport to HEOS: `src/device/heos.rs`, `src/device/actor/heos_player.rs`; commits `a4bfbf5`, `1f2acdc`, `853e836`. Tests: `heos_player_tests.rs` `heos_is_not_asked_below_comm_api_version_0301`, `the_media_player_shows_heos_on_network_audio`. remote-sim: `heos`, `media_info`
- [x] 5.2 HEOS retry in the library: commit `600bd4b`. Tests: `heos_player_tests.rs` `a_failed_first_heos_connect_is_tried_again`
- [x] 5.3 Graceful close of telnet and HEOS: commit `d28fa15` (the library closes them). Tests: `connect_tests.rs` `a_disconnect_closes_telnet_gracefully`; `heos_player_tests.rs` `a_disconnect_closes_heos_gracefully`

## 6. Media position

- [x] 6.1 Position of now with the time of that second: `shown_position_at`, `position_now`, `take_position` in `src/device/actor/heos_player.rs`; commits `0bab35e`, `e17ffc1`. Tests: `heos_player.rs` `sends_in_the_same_second_have_the_same_position_and_time`, `a_step_of_the_wall_clock_takes_the_position_again`
- [x] 6.2 One pre-filter of pairs: `PositionFilter` in `src/driver/position.rs`; PR #17, commit `e61f109`. Tests: `position.rs` `a_playing_pair_with_the_same_start_is_not_sent`, `a_change_to_playing_without_a_position_sends_the_sent_position_with_a_new_time`, `forget_pair_sends_the_next_pair`; `link.rs` `a_wake_and_a_connection_send_the_next_pair`. remote-sim: `position_sends`
- [x] 6.3 Position of an item without a HEOS position: `attributes` in `src/entities/media_player.rs:308`, `View::keep_position`. Tests: `heos_player_tests.rs` `a_new_heos_item_gets_the_position_0_and_keeps_it_until_heos_reports_one`, `the_same_heos_item_reported_again_sends_no_position`

## 7. Specs and ADRs

- [x] 7.1 Specs of the six capabilities in `specs/`, checked against the code at `c1cbe4b`
- [x] 7.2 ADRs 0015 to 0023, 0043 and 0044 in `docs/adr/`
- [x] 7.3 `npx -y @fission-ai/openspec@2.4.1 validate --changes --strict` passes

## Workflow follow-up

- This change was written and archived on the adoption day, 2026-12-19. The living specs under
  `openspec/specs/` are built from its ADDED requirements.
