# Tasks

Phase 1 is the code and its tests. Phase 2 (docs) can run next to it. Phase 3 depends on both.
Phase 4 needs a receiver and comes last.

## 1. Driver

- [x] 1.1 `src/driver/release_gate.rs`: `ReleaseGate` (`new`, `hold`) and `Held` (`take_standby_end`, `forget`); `src/driver/mod.rs` lists the module.
- [x] 1.2 `src/driver/entity_set.rs`: `Entities::gate`; `add_entities` makes the gate before the first entity and gives each handler a clone; `add` gives a later handler a clone.
- [x] 1.3 `src/driver/handlers.rs`: each handler has the gate; `queue` holds it, queues `StandbyEnded` when the gate has a release of a wanted receiver, and then the command.
- [x] 1.4 `src/driver/link.rs`: `release` sends `StandbyEnded` only when the gate still has the release, and forgets the releases of the gate at `Disconnect`; `wake` forgets them without an open `Connect`, which is also the start of the link.
- [x] 1.5 Tests in `src/driver/link.rs`: `a_command_before_the_link_sends_standby_ended_first` (fails without the gate in `queue`, and when the link sends `StandbyEnded` without the gate), `a_command_after_the_link_sends_no_standby_ended` (fails when the link does not take the release), `a_command_in_a_standby_leaves_the_disconnect_to_the_link` (fails when a handler takes a release while the receiver is not wanted), `a_command_without_a_release_is_sent_alone`, `a_command_after_a_standby_that_the_link_saw_sends_no_standby_ended` (fails when `Disconnect` does not forget), `the_start_of_the_link_takes_the_releases_of_the_gate_as_seen`, `the_commands_of_all_entities_send_one_standby_ended` (fails when `add` makes a new gate for a later entity) and the gate checks in `a_wake_without_a_connect_takes_the_releases_as_seen` (both fail when `wake` does not forget).
- [x] 1.6 Tests in `src/driver/release_gate.rs`: `a_release_with_its_wake_is_given_out_once`, `a_release_without_a_wake_stays_in_the_gate` (fails when a release is taken while the receiver is not wanted), `a_poisoned_gate_is_used_as_it_is` (fails when the lock is not used as it is), `alloc_look_without_a_release`.
- [x] 1.7 `src/driver/handlers/tests.rs`: `a_command_for_a_stopped_actor_is_refused` gives `queue` a gate; `a_command_that_wakes_the_remote_is_not_held_by_the_library` expects `StandbyEnded` before the command, as no link runs in it (fails without the gate in `queue`).
- [x] 1.8 Test in `src/device/actor/command_tests.rs`: `a_sequence_a_repeat_and_a_hold_after_a_standby_end_are_sent_in_full`, the order that the handler gives, for a sequence, a `send_cmd` with a repeat and a hold. The actor does not change, so no break of this change makes it fail.

## 2. Docs

- [x] 2.1 `docs/ARCHITECTURE.md`: the diagram, the link items, the handler items, the remote run item and the hold item.
- [x] 2.2 `CHANGELOG.md`, `## [Unreleased]`, `### Fixed`: one sentence in the line of the standby that is over before the driver sees it: the press that wakes the Remote is sent in full. No line of its own: no release has `StandbyEnded` without the gate.
- [x] 2.3 `docs/adr/0073-the-command-that-finds-the-end-of-a-standby-first-sends-standbyended-before-itself.md` with its line in `docs/adr/README.md`, and the note on the line of ADR 0071.
- [x] 2.4 `specs/remote-simulator/spec.md`: the requirement of the command of the wake-up says what `tools/remote-sim` does (a repeat of 3, and the check that the run was not cut). The tool does not change.

## 3. Verification (depends on 1 and 2)

- [x] 3.1 Clippy with all targets and the touched tests by name. Break checks: without the gate in `queue` and with a lock that is not used when poisoned, the tests of 1.5, 1.6 and 1.7 named for them fail; with a link that sends `StandbyEnded` without the gate, no forget in `wake` and at `Disconnect`, a take while the receiver is not wanted, and a new gate in `add`, the tests of 1.5 and 1.6 named for them fail.
- [x] 3.2 `tools/fmt-comments.sh --check` and `OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 validate --changes --strict --no-interactive`.
- [x] 3.3 The check commands of `README.md`, section "Development", once.

## 4. Device test (depends on 3)

- [ ] 4.1 `tools/remote-sim` with a real receiver, `--only suspended_wake`: the step passes, and in the case with a command the driver log has no "stopped, steps sent" line for the run of the wake-up (`DIM ?`). Only the dimmer changes, and the step sets it back.
