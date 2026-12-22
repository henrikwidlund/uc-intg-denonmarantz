# Tasks

## 1. Build version

- [x] 1.1 `build_version.rs`: `fit_version` and `check_length`. `build.rs` uses it: `git describe --long --always`, the dirty flag from `git status` with untracked files, `locales` and `build_version.rs` as build inputs, `.gitignore` and `.git/info/exclude` as rerun triggers. Tests in `build_version.rs`, for example `every_fitted_version_has_at_most_20_bytes` and `the_dirty_mark_takes_the_room_of_hash_characters`.
- [x] 1.2 `src/startup.rs`: `APP_VERSION` is the version of `build.rs`; `const_format` removed from `Cargo.toml` and `Cargo.lock`. `Dockerfile` copies `build_version.rs`.

## 2. Driver (file-disjoint from 1)

- [x] 2.1 `src/errors.rs`: `TooManyWaiting`, the prefix `Not possible: `, the debug text. Tests: `the_debug_text_is_short_and_on_one_line`, `device_stopped_error`. Error texts with a capital letter in `src/entities/`, `src/device/commands.rs` and `src/device/mod.rs`.
- [x] 2.2 `src/device/actor/command.rs`: a full queue answers `TooManyWaiting`. Test: `a_full_queue_drops_a_command_until_the_waiting_ones_are_sent`.
- [x] 2.3 `src/entities/remote.rs`: `MAX_PRESSES`. Tests: `the_remote_refuses_bad_commands` and the property test of sequences in `src/entities/command/tests.rs`.
- [x] 2.4 `src/entities/media_player.rs`: unknown commands and the command names of the remote entity are `Blocked`. Tests: `a_digit_above_9_is_blocked`, `a_simple_command_is_a_table_command_or_text_for_the_receiver`.
- [x] 2.5 `src/entities/select.rs`: `make_unique`, `source_labels`, `dirac_filter`. Tests: `make_unique_runs_until_all_labels_differ`, `a_dirac_option_selects_the_exact_name_first`, `a_source_name_equal_to_another_name_with_its_telnet_name_stays_selectable`.
- [x] 2.6 `src/setup/mod.rs`: brackets only around an IPv6 address. Test: `refused_addresses_are_echoed_on_one_line`.
- [x] 2.7 `src/device/discovery.rs`: `resolve` leaves out link-local IPv6 addresses. Test: `link_local_ipv6_addresses_are_left_out`.
- [x] 2.8 The press-and-hold switch is a parameter of `Manager::new`, `add_entities` and `sync`. Test: `the_remote_entity_gets_press_and_hold_from_the_switch`.
- [x] 2.9 Test helpers: `alloc_count::measure`, `base_cfg`, `definition`, `command_view`; `src/wait_limit_tests.rs` without the `pause(` helper.
- [x] 2.10 `src/entities/remote.rs`, `select.rs`, `switch.rs`, `number.rs`: a library command that the driver does not know is `Blocked` (`unknown` in each file, `no_command` in `src/entities/mod.rs`); `not_supported` has the text `Unknown command: ` and the name. Tests: `an_unknown_command_answers_ok` in each file, `stop_send_is_not_supported`, `without_press_and_hold_the_hold_commands_are_not_supported`.
- [x] 2.11 `src/entities/remote.rs`: in a sequence, a name that is answered with 400 or 501 wins over a name without a receiver command, in any order. Test: `the_remote_refuses_bad_commands`.
- [x] 2.12 `src/setup/mod.rs`: `parse_address` refuses a link-local IPv6 address without a zone; `is_link_local` of `src/device/discovery.rs` is shared. Tests: `a_link_local_address_needs_a_zone`, `a_link_local_address_round_trips_only_with_a_zone`, `configure_shows_the_page_again_for_a_bad_value`.

## 3. Tools and CI (file-disjoint from 1 and 2)

- [x] 3.1 `tools/fmt-comments.sh` and `.githooks/pre-commit`; the step "Comment wrap check" in the lint job of `.github/workflows/ci.yml`.
- [x] 3.2 `tools/openspec-version.py`: files that git does not ignore, commands without a version, a failed release lookup. `OPENSPEC_TELEMETRY=0` in the OpenSpec job.
- [x] 3.3 `.github/workflows/docker.yml`: the manifest digest must be a full SHA-256 digest. `.dockerignore`: `openspec/`, `.claude/`, `.agents/`, `.githooks/`.
- [x] 3.4 `tools/remote-sim`: the `states` step subscribes before `connect`; the version warning is not an expected warning. Two checks of the `debug_log` step are removed: no debug lines with no chosen level, and debug lines after a new start. They test the logger of the SDK, not the driver.
- [x] 3.5 `.github/workflows/openspec-version.yml`: no path filter: the workflow runs on each pull request and push to `main`. `openspec/README.md` says the same.

## 4. Docs

- [x] 4.1 `CHANGELOG.md` under `## [Unreleased]`, "Changed" and "Fixed".
- [x] 4.2 `README.md` (version rules, the checks), `CONTRIBUTING.md`, `tools/remote-sim/README.md`, `openspec/config.yaml` and `docs/workflow.md` (the comment wrap check in the list of checks).
- [x] 4.3 `docs/adr/0057-comments-wrap-at-100-columns-with-nightly-rustfmt-of-a-fixed-date.md` and its line in `docs/adr/README.md`.

## 5. Comment reformat (depends on 1 to 4)

- [ ] 5.1 Reformat comments with `tools/fmt-comments.sh` in its own commit. Commit order: the commit of this change first, the reformat commit right after it, both in one push. The step "Comment wrap check" of CI fails on the first commit alone, and so does the pre-commit hook: turn the hook on after the reformat commit.

## 6. Verification (depends on 1 to 5)

- [ ] 6.1 The checks of the project context, with `tools/fmt-comments.sh --check`.
- [ ] 6.2 `tools/remote-sim` with a real receiver: the `states` step and the `log` check. Ask first. No check needs a real Remote.
