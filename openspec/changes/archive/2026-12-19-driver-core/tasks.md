# Tasks

Backfill: every task was done before OpenSpec was adopted. Each task names the files that implement
the part, the commits that built it, and how it is verified. Group 5 uses the store of group 4.

## 1. Driver runtime

- [x] 1.1 `src/main.rs:32-96`: one-thread runtime with a `LocalSet`, start order, start failures, stop on Ctrl-C or SIGTERM with the `Stopped` line (built in `5b8f07c`, stop in `97ca5bd`, moved onto `ucr-integration` in `79bc8bf`); verified by the remote-sim check `driver_restart` (exit code 0 and the `Stopped` line)
- [x] 1.2 `resources/driver.json`, `src/configuration.rs:60-72`: metadata with driver id `denonavr_rs` and the `uc.expert` checkbox, version and release date of the build (`79bc8bf`); verified by `library_driver_metadata_is_valid` in `src/configuration.rs`
- [x] 1.3 `build.rs`, `src/startup.rs`: version from `UC_VERSION`, `git describe`, the short hash or `-non-git`, the dirty flag over the build inputs, `UC_RELEASE_DATE` (built in `5b8f07c`; `rust-toolchain.toml` added to the build inputs in `0d42c7c`); the Remote package build of `.github/workflows/build.yml` sets `UC_VERSION` to the version of the Remote package; no unit test
- [x] 1.4 `src/configuration.rs:17-58`, `src/main.rs:51-56`: `UC_PRESS_AND_HOLD` read once (`59cdc04`); verified by `env_switch_is_on_for_1_and_true_only`
- [x] 1.5 `Cargo.toml:11-15`: feature `mdns` on by default turns on the announcement of `ucr-integration` (`79bc8bf`); verified by clippy with `--no-default-features` in CI and by the mDNS step of `tools/manual_test.sh`

## 2. Logging

- [x] 2.1 `src/main.rs:42-46`, `:67-72`: library logger with the driver targets and the log level page (`79bc8bf`); verified by the remote-sim check `debug_log` with a real receiver
- [x] 2.2 `src/logging.rs`, `src/errors.rs`: text from the Remote cut to 100 characters, error texts to 300, line breaks escaped (`7ff698c`); verified by the tests in `src/logging.rs` and `src/errors.rs`
- [x] 2.3 `Cargo.toml:16-18`: feature `sensitive-logs` for the full telnet and HEOS lines; verified by clippy with `--features sensitive-logs` in CI

## 3. Panic recovery

- [x] 3.1 `Cargo.toml:91-95`: no `panic = "abort"` in the release profile (`a1108cd`)
- [x] 3.2 `src/panics.rs`: `PanicReport`, `Restarts` (3 in 10 minutes), `abort_on_panic` (`a1108cd`); verified by the tests in `src/panics.rs`, among them `three_restarts_in_the_window_then_none`
- [x] 3.3 `src/driver/manager.rs:435-493`, `src/setup/host.rs`, `src/setup/mod.rs:586-597`: restart, unreachable after the limit, start again after a saved setup (`a1108cd`); verified in `src/driver/manager/tests.rs` by `a_panic_of_a_real_actor_restarts_the_receiver`, `the_fourth_panic_in_the_window_leaves_the_receiver_unreachable`, `an_unchanged_setup_starts_an_unreachable_receiver_again`
- [x] 3.4 `src/errors.rs:80-85`, `src/device/mod.rs:35`: 503 "the receiver is not available" (`79bc8bf`, `a1108cd`); verified by `a_real_actor_past_the_limit_leaves_the_receiver_unreachable` in `src/driver/manager/tests.rs` and `a_command_for_a_stopped_actor_is_refused` in `src/driver/handlers/tests.rs`

## 4. Configuration store

- [x] 4.1 `src/config_store.rs:52-348`: `DeviceConfig` with the field names of the Python integration, the lenient reader, the kept unknown fields and the dropped retired fields (built in `5b8f07c`; Python-only fields dropped in `a856a5e`; warning for a value that does not load in `296648e`; volume step in `20e5cb4`; only the id must be valid and unknown fields are kept in `4a815eb`); verified by the tests of `src/config_store.rs` with the Python file `PYTHON_CONFIG`, among them `open_devices_reads_a_receiver_with_bad_values`, and by `found_values_keep_unknown_fields` in `src/driver/manager/tests.rs`
- [x] 4.2 `src/config_store.rs:1486-1590`: check, clean of learned texts, address rules (`7ff698c`, `79bc8bf`, `4a815eb`); verified by the tests and proptests of `src/config_store.rs`
- [x] 4.3 `src/config_store.rs:1859-1957`: `open_devices` with the move to `config.json.bad-<UTC time>` and the newest 3 moved files kept (`79bc8bf`, `4a815eb`, `5dd790f`); verified by `open_devices_moves_an_unreadable_file_aside`, `open_devices_moves_a_bad_file_aside`, `open_devices_reads_the_files_of_older_versions`, `bad_path_has_the_utc_time`, `bad_file_names`, `only_the_newest_bad_files_are_kept`, `few_bad_files_are_all_kept`, `the_moved_file_is_kept`
- [x] 4.4 `src/config_store.rs:1735-1857`: `merge` per value (`79bc8bf`); verified by the `merge_*` tests in `src/config_store.rs` and the setup tests in `src/setup/tests.rs`; remote-sim checks `backup_restore` and `config_file`

## 5. Receiver lifecycle

- [x] 5.1 `src/driver/manager.rs:170-383`: add, update, remove, skip of an empty id (`79bc8bf`); verified by `each_receiver_has_its_entities`, `a_receiver_with_an_empty_id_is_skipped`, `an_update_goes_to_the_same_actor`, `a_removed_receiver_leaves_the_library_before_its_actor_stops`
- [x] 5.2 `src/driver/entity_set.rs`: `add_entities` and `sync` (`79bc8bf`); verified by the tests in `src/driver/entity_set.rs` and `a_new_connection_mode_changes_the_entities`
- [x] 5.3 `src/driver/manager.rs:497-532`, `src/config_store.rs:1366`: found values stored, older ones only in part (`0b6ec5c`, `d4e10d6`, `79bc8bf`); verified by `found_values_are_stored_and_change_the_entities`, `found_values_of_an_older_version_do_not_undo_a_setup`, `a_found_address_does_not_undo_a_setup_address`
- [x] 5.4 `src/device/actor/config.rs:329-335`: info line `receiver values changed`; no unit test checks the line

## 6. Documentation

- [x] 6.1 README "Run on a computer", "Debug log", "Backup and restore", "Values in config.json", "Log format", "systemd journal"; `docs/ARCHITECTURE.md` "Components", "Device manager and link", "Panics"; `CHANGELOG.md` `[Unreleased]`
- [x] 6.2 `openspec validate --changes --strict` passes for this change

## Workflow follow-up

- Archived on the adoption day, 2026-12-19, as a backfill. There is no pull request for it: the
  behavior was built by the commits named above.
