# Tasks

Backfill: every task below was done before OpenSpec was adopted. Each names the files that
implement it, the commits that built it, and how it is verified. Groups 1 and 2 are independent;
group 3 depends on both, group 4 on 3.

## 1. Discovery and identification

- [x] 1.1 `src/device/discovery.rs`: network search (`discover`, `discover_for`), host name resolve, `identify` with the stored receiver type, `Identified::new` with the reasons to refuse a receiver; commits `db0702b`, `e1b380e`, `ff39174`, `3d31ff1`; verified by the unit tests in `src/device/discovery.rs` and `the_reason_is_given_when_a_receiver_cannot_be_used`, `a_receiver_without_its_description_is_not_added`, `an_old_receiver_gets_its_serial_number_as_id` in `src/setup/tests.rs`
- [x] 1.2 `src/config_store.rs`: `id`, `id_kind`, `serial`, `mac`, `same_receiver`, `same_ids`, `cleaned_serial`; commit `db0702b`; verified by the `config_store` unit tests for the id kind and the serial number rules
- [x] 1.3 `src/device/actor/connect.rs`: `look_up`, `identify_by_name`, `other_receiver`; commits `0b6ec5c`, `21fa70d`, `db0702b`; verified by `src/device/actor/connect_tests.rs` (`a_receiver_with_a_new_address_is_found_by_its_serial_number`, `the_host_name_is_resolved_when_the_stored_address_fails`, `another_receiver_at_the_stored_address_is_not_used` and the related tests) and the remote-sim check `address_lookup`

## 2. Probe

- [x] 2.1 `src/device/discovery.rs`: `PROBE_LIMIT`, `PROBE_TRIES`, `ReadGate`, `GatedAvr`, `probe`, `probe_within` with the HEOS wait; `clippy.toml` refuses the ungated reads; commit `a774a43`; verified by `src/device/actor/probe_tests.rs` (`the_tries_of_a_probe_share_one_time_limit`, `a_refresh_waits_for_the_end_of_a_probe_on_the_same_connection`, `the_probe_does_not_run_while_the_main_zone_is_off`)
- [x] 2.2 `src/device/actor/probe.rs`: `on_probe`, `setup_step`, `PROBE_LINK_WAIT`; `src/config_store.rs`: `probe_due`, `add_probe`, `keep_learned`; commits `a774a43`, `6544be7`, `1c81203`; verified by `src/device/actor/probe_tests.rs` (`a_setup_probe_ends_a_probe_of_the_actor`, `a_setup_probe_waits_for_the_telnet_connection_of_the_actor`, `the_probe_of_a_setup_that_is_gone_is_stored`, `a_firmware_change_probes_the_receiver_again`, `a_probe_that_is_not_complete_is_not_made_again_in_the_same_connection`)

## 3. Setup flow

- [x] 3.1 `src/setup/mod.rs`, `src/setup/pages.rs`, `src/setup/network.rs`, `locales/en_US.json`, `resources/driver.json`: `DenonSetup` on `DeviceSetupFlow` with `discover`, `pair`, `configure_device`, `check_restore`, `merge`; the options, configure, probing and turn-on pages; address parsing and host names; PR #17 (`79bc8bf`), commits `20e5cb4`, `0e78f03`, `85a2574`, `339a2e4` (setup error texts); verified by the tests in `src/setup/tests.rs`, among them `a_first_setup_adds_the_one_found_receiver`, `an_entered_address_adds_the_receiver_there`, `a_probe_with_the_main_zone_off_asks_to_turn_it_on`, `configure_in_the_advanced_setup_changes_the_address`, `another_receiver_at_the_address_keeps_the_entries_of_the_page`, `the_signal_time_is_0_or_at_least_the_lowest_time`, `setup_errors_have_kind_and_text`, `store_errors_have_kind_and_text`, `a_failed_search_ends_the_setup`, and the property tests `address_rule`, `parse_address_never_panics` and `options_read_never_panics_and_keeps_the_signal_time_in_range`
- [x] 3.2 `src/setup/host.rs`, `src/driver/manager.rs`: `ManagerHost` with `probe` and `start_again`; PR #17 (`79bc8bf`), commit `a1108cd`; verified by `src/driver/manager/tests.rs` (`a_probe_goes_through_the_actor`, `a_probe_of_an_unreachable_receiver_is_no_link`, `an_unchanged_setup_starts_an_unreachable_receiver_again`)
- [x] 3.3 No setup time limit by default: the driver sets no limit and keeps the default of the library, which reads `UC_SETUP_TIMEOUT`; PR #17 (`79bc8bf`); no own test: the driver has no code for it (`TestDriver` sets `setup_timeout(Duration::ZERO)`, which is no limit, `src/test_support.rs:149`)

## 4. Documentation and device checks

- [x] 4.1 README "Install on the Remote", "Setup options", "The probe", "Troubleshooting", "Backup and restore", "Values in config.json", "Connections", "Address and host name"; ARCHITECTURE "Setup"; CHANGELOG entries for each user-visible part
- [x] 4.2 remote-sim checks with a real receiver: `setup`, `abort_setup`, `http_mode`, `configure_options`, `probe_again`, `backup_restore`, `address_lookup`, `python_config`

## Workflow follow-up

- This change is a backfill. It was written and archived on the adoption day, 2026-12-19, with no
  pull request of its own for the code.
