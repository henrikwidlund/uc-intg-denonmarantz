# Tasks

## 1. The type

- [x] 1.1 `src/errors.rs`: `BlockReason` with `level`, `Display` and `Debug`; `ServiceError::Blocked(BlockReason)`; the conversions from the library errors, the HEOS errors and `CommandError::Conflict` give `Text`; the conversion to `CommandError::Conflict` keeps its text. Tests: `each_reason_writes_its_text` (also against `README.md`), `a_reason_with_data_is_short_and_on_one_line`, `only_a_dirac_live_reason_is_logged_at_info`; the tests of the `Display`, `Debug` and `CommandError` texts of `ServiceError` use `Text`.

## 2. The reasons (depends on 1)

- [x] 2.1 `src/entities/speakers.rs`: `check` returns `FilterActive` and `FilterNotKnown`; `FILTER_ACTIVE`, `FILTER_NOT_KNOWN` and `is_reason` are removed. Test: `a_refusal_answers_ok_and_is_logged_at_info`.
- [x] 2.2 `src/entities/media_player.rs`: `no_command` takes the name as a `Cow` and builds `NoCommand`; `SimpleText::RemoteCommand` has the static name. `src/entities/mod.rs`: `no_command` takes a static name. Test: `a_simple_command_is_a_table_command_or_text_for_the_receiver` checks that the name is borrowed.
- [x] 2.3 `src/entities/switch.rs`, `src/entities/number.rs`, `src/device/commands.rs`: the fixed texts are `State`. `src/entities/select.rs` (`unknown_option`), `src/entities/number.rs` (`refused`): `Text`.
- [x] 2.4 `src/device/actor/command.rs`: `sent` asks `BlockReason::level`; `blocked_level` is removed. `src/entities/command/mod.rs`: `log_refused` asks `BlockReason::level`. Test: `a_command_held_back_for_a_dirac_filter_is_logged_at_info`.
- [x] 2.5 The asserts that compare a `Blocked` error name the variant: `src/device/command_tests.rs`, `src/device/actor/command_tests.rs`, `src/device/actor/state_tests.rs`, `src/entities/command/tests.rs`.

## 3. Allocation tests (depends on 2)

- [x] 3.1 `src/entities/alloc_tests.rs`: `alloc_parse_of_a_command_without_a_receiver_command` (`fast_forward` of the media player through `Command::from_entity`) and `alloc_dirac_check_under_an_active_filter` (`speakers::check`), both with the exact count 0.

## 4. Docs

- [x] 4.1 `docs/ARCHITECTURE.md`: `BlockReason::level` in place of `command::blocked_level`. No `CHANGELOG.md` entry: users notice nothing.
- [x] 4.2 `docs/adr/0065-a-command-that-is-not-possible-carries-a-typed-reason.md` with its line in `docs/adr/README.md`.

## 5. Verification (depends on 1 to 4)

- [x] 5.1 Clippy for the driver and the touched tests by name. The sim test `refused_codes_match_the_driver_source`, which reads `src/errors.rs`. Break checks: `BlockReason::level` with debug for the filter reasons makes `only_a_dirac_live_reason_is_logged_at_info` fail; a `no_command` that copies the name and a `check` that builds a text make the two allocation tests fail.
- [x] 5.2 The full checks of the project context, with the OpenSpec validation.
- [x] 5.3 `tools/remote-sim` with a real receiver, in the next combined run: a command that is not possible is still answered OK and logged at debug, and the log step reports no warning. The sim sends no speaker setting command under an active Dirac Live filter, so the info level of the filter reasons is checked by the unit tests only. Ask first. No check needs a real Remote.
