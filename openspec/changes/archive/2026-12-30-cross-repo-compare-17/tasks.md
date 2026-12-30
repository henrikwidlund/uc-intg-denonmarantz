# Tasks

Phase 1 is the behavior change. Phase 2 has the other points of the compare, which change no
behavior and touch other files. Phase 3 depends on both.

## 1. Command names without a receiver command

- [x] 1.1 `src/entities/media_player.rs`: `NO_COMMAND_WITH_PARAMETER` (`join`, `set_group`, `group_volume`, `seek`, `play_media`); `named` returns `no_command` for these names before it asks the library; the doc of `named`.
- [x] 1.2 Tests in `src/entities/command/tests.rs`: `a_command_name_that_needs_a_parameter_is_blocked_or_a_bad_request` (five names OK and five names a bad request, through `named`, `send_cmd`, a sequence and a hold; fails without the early return in `named`), `group_and_transfer_commands_send_nothing` (the names of the remote entity are `Blocked`) and `the_remote_refuses_bad_commands` (the names that stay a bad request).
- [x] 1.3 `CHANGELOG.md`, `## [Unreleased]`, `### Changed`: the five command names are answered OK.

## 2. Other points of the compare (no behavior change)

- [x] 2.1 `clippy.toml`: `await-holding-invalid-types` for the held release gate; the line `allow-expect-in-tests` is removed, because the lint `expect_used` is not on.
- [x] 2.2 `src/driver/release_gate.rs`: `#[must_use]` on `ReleaseGate::hold`, the module doc on a release while the standby goes on, and the test `a_release_is_found_with_the_budget_used_up` (fails without `tokio::task::unconstrained` in `poll_once`).
- [x] 2.3 Tests in `src/driver/link.rs`: `a_wake_that_a_command_found_first_sends_the_next_pair` (fails when the link forgets the pair only with its own `StandbyEnded`), `a_refused_command_leaves_the_release_to_the_link` (fails when `send` takes the release before the parse), and a number command in `the_commands_of_all_entities_send_one_standby_ended`. The doc of `send` in `src/driver/handlers.rs`.
- [x] 2.4 `src/test_support.rs`: `TaskPanics`; the tasks of `Fake`, `FakeWeb`, `FakeTelnet` and `FakeHeos` run through it, and each fake checks it when it is dropped. Test `a_panic_in_a_task_of_the_fake_fails_its_drop`.
- [x] 2.5 `README.md` (the log line of the backup data) and `CONTRIBUTING.md` (approval for a breaking change for users).
- [x] 2.6 Test tools: `tools/remote-sim/src/driver.rs` (the test `a_dropped_stop_keeps_the_child_for_the_next_stop` needs a stop that did not end at its first poll), `tools/remote-sim/src/checks.rs` and `tools/remote-sim/README.md` (the step `suspended_wake` writes one line with its time for each action), `tools/manual_test.sh` (the step "Changed feature without adding the entity again") and the list of its steps in `README.md`.

## 3. Verification (depends on 1 and 2)

- [x] 3.1 Clippy with all targets and the touched tests by name, with the break checks named in 1.2, 2.2 and 2.3.
- [x] 3.2 `OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 validate --changes --strict --no-interactive`.
- [x] 3.3 The check commands of `README.md`, section "Development", once.

No receiver task: the change of phase 1 is in the parse of a command name, and nothing reaches the
receiver before or after it (design.md, Migration Plan).

## 4. Remote test

- [x] 4.1 Run the step "Changed feature without adding the entity again" of `tools/manual_test.sh` with a real Remote and record the result. Result (2026-12-30): the step was not run with this driver. The maintainer tested the same question with the Apple TV driver on a real Remote: the Remote takes changed features of a media player (repeat, shuffle, the volume slider) without adding the entity again. Both drivers give the entity its new definition with the same library call (`redefine`, `src/driver/entity_set.rs`). Not tested: the UI pages of the remote entity and the simple commands of both entities.
- [x] 4.2 Texts that follow the result of 4.1: `README.md` (a change of the receiver values, "Setup options"), `docs/ARCHITECTURE.md`, the requirements "The log names a change of the receiver values" (receiver-lifecycle) and "The media player has the HEOS features when the receiver may have HEOS" (media-player), and the doc of `HEOS_FEATURES` in `src/entities/media_player.rs`. The texts for UI pages and simple commands stay.
