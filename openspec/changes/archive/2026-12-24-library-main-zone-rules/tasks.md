# Tasks

## 1. Pin

- [x] 1.1 Read the library diff `7371607..47e9485` for the speaker rules (ADR 0064): `telnet/speaker.rs` is the only source file with a change, next to its re-export in `telnet/mod.rs`.
- [x] 1.2 `Cargo.toml` and `tools/remote-sim/Cargo.toml`: the `rev` of `denon-marantz` and `denon-marantz-heos`. Both `Cargo.lock` files with `cargo update -p denon-marantz`.

## 2. Driver (depends on 1)

- [x] 2.1 `src/device/commands.rs`, `action_marks_filter`: the text of a simple command and text of the user ask `turns_main_zone_on` and `selects_main_source` of the library. Test: `the_actions_that_make_the_filter_of_the_state_old_are_found` with `INPUT_TV`, `SITV`, ` si cd `, `SITV?`, `SI` (mark after the start) and `SI?`, ` si ? `, `Z2TV`, `SVTV` (no mark).
- [x] 2.2 `src/entities/speakers.rs`: `turns_main_on` and its test `the_texts_that_can_turn_the_main_zone_on_are_found` are removed; the library has the same test cases.
- [x] 2.3 `src/device/actor/command_tests.rs`: the test `a_source_select_of_the_remote_entity_after_the_start_holds_speaker_settings_back` (fails without 2.1); `text_of_the_user_is_checked_for_speaker_settings_in_its_edge_cases` also refuses `PSBSC 8?` (fails with the old pin).

## 3. Docs

- [x] 3.1 `README.md`, section "Speaker settings and Dirac Live": the query form and the source select of the remote entity. `docs/ARCHITECTURE.md`: the two library functions, ADR 0070.
- [x] 3.2 `docs/adr/0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md` with its line in `docs/adr/README.md`; the lines of ADR 0061, ADR 0064 and ADR 0066 in the index name it.
- [x] 3.3 `CHANGELOG.md`, `## [Unreleased]`: the entry of the Dirac Live rule names the source commands `INPUT_PHONO` to `INPUT_HD_RADIO`, text like `SITV` and the text with a value in front of the `?`.

## 4. Verification (depends on 1 to 3)

- [x] 4.1 Clippy with all targets and the touched tests by name. One break check: `action_marks_filter` without `selects_main_source` makes the two tests of 2.1 and 2.3 fail.
- [x] 4.2 The full checks of the project context, with `cargo deny --locked check` and `cargo audit` for both lock files.
- [x] 4.3 `tools/remote-sim` with a real receiver, in the next combined run: the command steps and the Dirac Live guard. Ask first. No check needs a real Remote.
