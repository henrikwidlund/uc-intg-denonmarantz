# Tasks

## 1. Library pin

- [x] 1.1 `Cargo.toml` and `tools/remote-sim/Cargo.toml`: the rev `737160782a2103cdfe419ee712ea14419e9b726c`. Both lock files: `cargo update` for the six library crates only.
- [x] 1.2 `THIRD-PARTY-LICENSES.md`: `tools/third-party-licenses.sh` (the lock file has `if-addrs` 0.16.0).

## 2. Driver (depends on 1)

- [x] 2.1 `src/speaker_text.rs`: `table_text_changes_speakers` asks `changes_speaker_setting` of the library; `changes_speakers` and `is_query` are removed with their tests. Tests: `a_name_and_a_value_are_checked_as_one_text` (the join, also for a text that is longer than the buffer), `a_table_text_counts_if_one_of_its_values_changes_a_speaker_setting`.
- [x] 2.2 `src/entities/speakers.rs`: `switch_setting` and `number_step`; `switch_changes_speakers` and `number_changes_speakers` ask the typed command; `selects_preset`, `selects_filter_slot`, `setting_changes_speakers` and their tests are removed. Test: `the_switches_and_numbers_of_the_speaker_settings_are_found` also compares each kind with the text rule.
- [x] 2.3 `src/device/commands.rs`: `checked_toggle` asks `Command::changes_speaker_setting` and has no `brand` argument; text of the user asks `changes_speaker_setting`; `action_marks_filter` asks `selects_speaker_preset` and `selects_dirac_slot`. Test: `the_actions_that_make_the_filter_of_the_state_old_are_found` with `SPPR 2?`, `SP PR 1`, `SPPR ??`, `SPPR`, `PSDIRAC 1?` (mark) and ` sppr? `, `PSDIRAC ?` (no mark).
- [x] 2.4 `src/device/actor/command_tests.rs`: the end-to-end test `text_of_the_user_is_checked_for_speaker_settings_in_its_edge_cases` (AC3550). With an active filter, the texts `PSSWR OFF?`, `cvsw off`, `CVZRL ?` and `CVFL 50?` are refused and `CVFL ?`, `PSSWL2 ?`, `CVSW ON` and `CVTTR UP` are sent.

## 3. Sim (file-disjoint from 2, depends on 1)

- [x] 3.1 `tools/remote-sim/src/subwoofer.rs` and `src/restore.rs`: `changes_speaker_setting` of the library. `src/checks.rs` is not changed: it asks `table_text_changes_speakers`.

## 4. Docs

- [x] 4.1 `docs/ARCHITECTURE.md`: the library decides. `tools/remote-sim/README.md`: one line. No `CHANGELOG.md` entry: users notice nothing, and the Dirac Live rule is not released.
- [x] 4.2 `docs/adr/0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md` with its line in `docs/adr/README.md` (AC3549); the lines of ADR 0061 and ADR 0062 in the index name it.

## 5. Verification (depends on 1 to 4)

- [x] 5.1 Clippy for the driver and the sim, and the touched tests by name. One break check: `selects_speaker_preset` replaced by a rule that ends at a `?` makes `the_actions_that_make_the_filter_of_the_state_old_are_found` fail. A second break check: text of the user that skips `changes_speaker_setting` makes `text_of_the_user_is_checked_for_speaker_settings_in_its_edge_cases` fail.
- [x] 5.2 The full checks of the project context, with `cargo deny check` for both lock files and the OpenSpec validation.
- [x] 5.3 `tools/remote-sim` with a real receiver, in the next combined run. Ask first. No check needs a real Remote.
