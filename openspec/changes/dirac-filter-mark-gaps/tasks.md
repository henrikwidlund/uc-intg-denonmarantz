# Tasks

## 1. Driver

- [x] 1.1 `src/device/actor/state.rs`, `changed`: the first speaker preset report sets the filter mark when the start has ended (`!self.start_wait`). Test (fails without the fix): `the_first_speaker_preset_report_after_the_start_holds_speaker_settings_back`. `the_first_speaker_preset_report_of_a_connection_holds_no_command_back` still passes.
- [x] 1.2 `src/device/commands.rs`: `Expected::mark_select` and `Expected::mark_main_on` return a `Marked`, which tells the actor at its drop; `mark_around` uses `mark_select`; the select arm of `run` sets no mark itself; `select_command` takes `&Expected`. `src/device/mod.rs`: `Expected` is re-exported for the entity code.
- [x] 1.3 `src/entities/select.rs`, `select_option`: takes `&Expected`; the marks of the speaker preset, the filter slot and the source are set after the option is found. Tests (fail without the fix): `the_selects_that_set_the_filter_mark_tell_when_their_send_has_ended` (a preset option that is not valid sets no mark; each select tells; a source select sets the mark only after the start), `a_source_select_of_the_select_entity_after_the_start_holds_speaker_settings_back`.
- [x] 1.4 Docs in the code: `select_option`, `Expected::tell_marks`, `Expected::filter`, `InternalMsg::FilterMarked`, `DenonActor::read_old_filter` say what the code does.

## 2. Test helpers (test code only, same files as the tests of 1)

- [x] 2.1 `Fake::start_with_dirac` replaces the device information literal in `src/device/command_tests.rs`.
- [x] 2.2 `with_dirac_off` and `send_cmd` live in `src/device/actor/tests.rs`; `answers_filter_off` and `front_left_up` of `state_tests.rs` are removed.
- [x] 2.3 `until_a_level_is_sent(rig, levels)` in `src/device/actor/command_tests.rs` replaces its seven copies. No test loses a check.

## 3. Docs

- [x] 3.1 `README.md`, section "Speaker settings and Dirac Live": the source select of the input source select. `docs/ARCHITECTURE.md`: where the marks are decided, ADR 0066.
- [x] 3.2 `docs/adr/0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md` with its line in `docs/adr/README.md`; the line of ADR 0062 in the index names it.
- [x] 3.3 `CHANGELOG.md`, `## [Unreleased]`: the entry of the Dirac Live rule names the source select of the select entity too.

## 4. Verification (depends on 1 to 3)

- [x] 4.1 Clippy with all targets and the touched tests by name. One break check: without the three fixes (the mark at a first late report, the mark of the source select, the preset mark through `Marked` after the option check) the three new tests fail.
- [x] 4.2 `npx @fission-ai/openspec@2.4.1 validate --changes --strict`.
- [ ] 4.3 The full checks of the project context.
- [ ] 4.4 `tools/remote-sim` with a real receiver, in the next combined run: the steps that use the selects and the Dirac Live guard. Ask first. No check needs a real Remote.
