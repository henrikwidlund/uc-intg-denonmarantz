# Tasks

## 1. Driver

- [x] 1.1 `src/entities/media_player.rs`: `parse` answers a hold and a release with `not_supported` (501); the doc of `parse`. Test: `without_press_and_hold_the_media_player_parse_does_not_support_a_hold_and_a_release` in `src/entities/command/tests.rs`.
- [x] 1.2 `src/device/actor/state.rs`: `send_capacity` gives the count of the entities that show a dirty group (`sent_kinds`, which the send also uses) for a set with the sound settings group or the signal group (`LARGE_GROUPS`), which a send of all groups also is, else `PART_CAPACITY`. `src/entities/alloc_tests.rs` uses it; the limit of `alloc_sound_settings_update` is 14 allocations and 2,250 bytes (measured: 13 and 2,136), the limit of `alloc_signal_update` is 18 allocations and 1,120 bytes (measured: 17 and 1,060). The scenario with the sound limit in the spec delta `test-conventions` of the open change `more-switches-and-numbers` has the new number.
- [x] 1.3 `src/device/actor/config.rs`: `save_names` calls `config_changed`.
- [x] 1.4 `src/configuration.rs`: `unknown_switch` builds the warning text. Test: `the_warning_for_an_unknown_switch_value_names_it`.
- [x] 1.5 `src/driver/manager/tests.rs`: `a_store_change_with_lower_learned_values_starts_a_receiver_with_them`.
- [x] 1.6 `src/test_support.rs`: the shared `subscribe` helper, used in `src/driver/link.rs`, `src/driver/manager/tests.rs` and `src/driver/handlers/tests.rs`.
- [x] 1.7 Test names for both entities: `the_entities_get_press_and_hold_from_the_switch`, `the_manager_passes_press_and_hold_to_the_entities`. Comments and docs: `src/setup/mod.rs`, the module doc of `src/driver/manager.rs`, the log text in `src/device/actor/probe.rs`, the comment on the shutdown signal in `src/main.rs`.

## 2. Sim, scripts and CI (file-disjoint from 1)

- [x] 2.1 `tools/remote-sim`: the step `standby_run` in `src/checks.rs`, `STEPS`, `OPT_IN_STEPS` and `middle_steps` in `src/main.rs`, and `README.md`. Tests of the step lists: `step_lists_are_parts_of_steps`, `steps_match_run`.
- [x] 2.2 `tools/release.sh`: `--check-notes` writes a temporary file first and takes a relative file from the folder of the caller; the header comment. Checked by hand: a version with a section (no file, a relative file from another folder, an absolute file) and a version without a section, which makes no file; `bash -n` passes.
- [x] 2.3 `.github/workflows/build.yml`: the jobs `release-notes`, `attest` and `release` run on `ubuntu-latest`.
- [x] 2.4 `tools/manual_test.sh`: the optional press-and-hold step asks for a hold with the media player open. `tools/remote-sim/src/checks.rs` and `src/checks/keys.rs`: a comment and two texts.
- [x] 2.5 `.github/workflows/build.yml`: the job `release` gets the step "Check that CI passed for the tag commit" as its first step and the permission `actions: read`. `README.md`: one line in the release list.
- [x] 2.6 `.github/workflows/docker.yml`: the job `merge` gets the same step as its first step and the permission `actions: read`. `README.md`: the line in the release list names the image.

## 3. Docs

- [x] 3.1 `README.md`: the contents entry for "Press-and-hold", the firmware version next to the Integration API version, one install command and two check commands in the development block. `docs/ARCHITECTURE.md`: the Dirac Live filter mark and the read after a power on.
- [x] 3.2 `CHANGELOG.md` under `## [Unreleased]`, "Changed": the firmware version and the warning text. No entry for the 501 answer: a Remote sees no change. No new ADR for this task.
- [x] 3.3 `docs/adr/`: ADR 0062 (when the selected Dirac Live filter counts as not known) and ADR 0063 (a release and the Docker image tags need a passed CI run), with their lines in `docs/adr/README.md`.

## 4. Rule files and OpenSpec tooling (file-disjoint from 1 to 3)

- [x] 4.1 `AGENTS.md`: four rule lines that the libraries have (results as they are, performance and allocations, simple American English with comments that describe the code as it is, no removed comment), and the Dirac Live test rule in the words of `tools/remote-sim/README.md`.
- [x] 4.2 `tools/openspec-version.py`: the MIT notice of its source. `openspec/schemas/spec-driven-with-adr/LICENSE`: the notices of both sources of the schema; `openspec/README.md` names the file.
- [x] 4.3 `openspec/README.md`, `openspec/config.yaml`, `docs/workflow.md`: the OpenSpec commands in the form CI runs, no version number in prose, `init` with the pinned `npx` form. `.github/workflows/ci.yml`: one comment.
- [x] 4.4 `.gitignore`: `.DS_Store`. `.github/ISSUE_TEMPLATE/bug_report.yml`: the placeholder has a firmware version. `Cargo.toml`: a reason for each lint that is allowed.

## 5. Verification (depends on 1 to 4)

- [ ] 5.1 The checks of the project context, with `tools/fmt-comments.sh --check` and the OpenSpec validation in the form of `openspec/config.yaml`.
- [ ] 5.2 `tools/remote-sim --only standby_run` with a real receiver. Ask first. No check needs a real Remote.
