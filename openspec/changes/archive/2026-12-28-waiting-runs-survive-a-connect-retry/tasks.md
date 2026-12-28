# Tasks

One phase of code: all tasks of phase 1 touch the device actor. Phase 2 (docs) can run next to
it. Phase 3 depends on both.

## 1. Actor

- [x] 1.1 `src/device/actor/mod.rs`: `CloseKind` (`Plain`, `ConnectRetry`) and the docs of `run_stop` and `send_stop`.
- [x] 1.2 `src/device/actor/connect.rs`: `connect_failed` closes with `CloseKind::ConnectRetry` when the next connect starts at once; `lost_connection_for` and `close_for` take the kind; `close_for` calls `stop_sends` for `ConnectRetry` and `stop_runs` for `Plain`.
- [x] 1.3 `src/device/actor/command.rs`: `spawn_run` keeps the values of the run in `WaitingRun`; `wait_for_run` waits again when the wait ended without a stop, there is no receiver, a connect that commands wait for runs, and the deadline has not passed. `HeldRepeat::ended` also ends a hold whose first send went to the receiver of a connect that was closed.
- [x] 1.4 Tests in `src/device/actor/command_tests.rs`: `a_sequence_that_waits_for_a_failed_connect_is_sent_after_a_retry_at_once` and `a_hold_that_waits_at_a_failed_connect_repeats_after_a_retry_at_once` (both also without the request of a Remote; both fail when the retry close calls `stop_runs`, the first also when the run does not wait again), `a_hold_during_the_start_ends_at_a_failed_connect_that_is_retried`. Test in `src/device/actor/command.rs`: `a_hold_that_ended_before_its_first_send_ended_does_not_repeat` (fails when `HeldRepeat::ended` does not read the attempt).
- [x] 1.5 Tests for the `StandbyEnded` rules that had none: `a_new_value_of_sends_while_the_run_waits_for_the_lock_does_not_stop_it` (`src/device/command_tests.rs`), `a_standby_end_ends_a_reconnect_wait` and `a_connect_asked_during_a_connect_retries_at_once` for `Connect` and `StandbyEnded` (`src/device/actor/connect_tests.rs`; the `StandbyEnded` case of `a_connect_asked_during_a_connect_retries_at_once` fails when `standby_ended` calls `start_connect`), `a_command_in_one_batch_with_a_standby_end_is_sent` (`src/device/actor/command_tests.rs`).
- [x] 1.6 `a_standby_end_ends_the_repeat_of_a_held_button`: the second half also checks that nothing closes.
- [x] 1.7 `src/device/actor/command.rs`: `send_to` and `send_again` return the start of the send that was done, and `spawn_repeat` gets it as the start of the repeat clock. Test `a_hold_whose_first_send_waits_for_the_next_connect_repeats_at_its_pace` (`src/device/actor/command_tests.rs`; fails when the clock starts before the wait for the next connect).
- [x] 1.8 Tests in `src/device/actor/command_tests.rs`: `a_hold_in_flight_at_a_failed_connect_that_is_retried_does_not_repeat` (fails when the actor does not give the hold the attempt of the connect whose receiver its first send uses), `a_sequence_that_waits_for_a_retried_connect_is_not_sent_after_its_deadline` (fails when the run waits again after its deadline; the log line of the run is not checked, the actor tests do not read the log) and `a_new_command_ends_a_sequence_that_waits_for_a_retried_connect`. No test fails when the retry close does not call `stop_sends`: `early_end` ends the same repeat (design.md, Decision 2).
- [x] 1.9 `end_connect` is a shared test helper in `src/device/actor/tests.rs`.

## 2. Docs

- [x] 2.1 `docs/ARCHITECTURE.md`: the item of a `Connect` while a connect runs, the remote run item and the two stop items of the holds.
- [x] 2.2 `CHANGELOG.md`, `## [Unreleased]`, `### Fixed`: a sequence or a held button that is pressed while the Remote wakes is not lost when one try to connect fails.
- [x] 2.3 `docs/adr/0072-the-close-of-a-failed-connect-that-is-retried-at-once-keeps-what-waits.md` with its line in `docs/adr/README.md`.

## 3. Verification (depends on 1 and 2)

- [x] 3.1 Clippy with all targets and the touched tests by name. Break checks: with a retry close that calls `stop_runs`, a `standby_ended` that calls `start_connect` and a `HeldRepeat::ended` that does not read the attempt, the tests of 1.4 and 1.5 named for them fail; with no second wait in `wait_for_run`, the sequence test fails. With a repeat clock that starts before the wait, no attempt for the hold in `command` and no deadline check before the second wait, the tests of 1.7 and 1.8 named for them fail.
- [x] 3.2 `OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 validate --changes --strict --no-interactive`.
- [x] 3.3 The check commands of `README.md`, section "Development", once.

No device task: `tools/remote-sim` cannot make a receiver fail one connect and accept the next
(design.md, Migration Plan).
