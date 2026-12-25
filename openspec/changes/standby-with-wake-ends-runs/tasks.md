# Tasks

Phase 2 depends on phase 1 (the new message). Phase 3 can run next to phases 1 and 2: it
touches only `tools/remote-sim`. Phase 5 depends on all others.

## 1. Actor

- [x] 1.1 `src/device/mod.rs`: `DeviceMsg::StandbyEnded` with its doc. `src/device/actor/mod.rs`: the dispatch to `standby_ended`, and the field `send_stop` next to `run_stop`.
- [x] 1.2 `src/device/actor/command.rs`: `stop_runs` gives both channels a new value; `stop_sends` gives only `send_stop` one; the steps of a remote run (`run_steps` in `src/device/commands.rs`) watch `run_stop` until the first step has the command lock and a `send_stop` receiver that is subscribed at that point; `held_repeat` subscribes to `run_stop`, and `spawn_repeat` subscribes to `send_stop` when it starts the repeat.
- [x] 1.3 `src/device/actor/connect.rs`: `standby_ended` calls `stop_sends` and then `start_connect_for_remote`. It does not raise `disconnects`, does not clear `want` and closes nothing.
- [x] 1.4 Tests in `src/device/actor/command_tests.rs` (each fails with one of these breaks: `stop_sends` does nothing, `stop_sends` calls `stop_runs`, `standby_ended` calls `disconnect`, `spawn_repeat` does not check `run_stop`, the first step of a run does not watch `run_stop`): `a_standby_end_stops_a_remote_run_that_sends` (also: the count of `Disconnected` statuses, `disconnects`, the connection generation and `want` stay), `a_standby_end_ends_the_repeat_of_a_held_button` (connected, and during the start), `a_hold_that_waits_at_a_standby_end_repeats_until_its_release`, `a_hold_released_while_it_waits_does_not_repeat_after_a_standby_end`, `a_command_that_waits_for_a_connect_is_sent_after_a_standby_end`, `a_sequence_that_waits_for_a_connect_is_sent_after_a_standby_end`, `a_sequence_that_waits_for_the_lock_is_sent_after_a_standby_end`, `a_new_command_stops_a_sequence_that_waits_for_the_lock`, `a_standby_end_in_a_disconnect_wait_keeps_the_connection`.

## 2. Link (depends on 1)

- [x] 2.1 `src/driver/link.rs`: the release branch waits with `Wanted::released` and comes before the wake branch; `release` sends `StandbyEnded` (and `RefreshPosition` when connected) for a release with its wake after which the receiver is wanted, else `Disconnect`; `wake` takes the releases so far as seen when the link has no open `Connect`; the module doc.
- [x] 2.2 Tests in `src/driver/link.rs`: `a_standby_before_the_connect_does_not_disconnect`, `a_quick_standby_sends_standby_ended` (fails with the wait for the value), `a_wake_without_a_connect_takes_the_releases_as_seen`, `a_release_with_its_wake_sends_one_message`, `a_release_with_its_wake_takes_the_releases_as_seen`, `a_wake_that_is_not_wanted_anymore_disconnects`; `a_wake_and_a_connection_send_the_next_pair` also checks the next pair after a standby found with its end. The test link has a suspend gate, so that the link finds a standby and its end at once.

## 3. Sim (file-disjoint from 1 and 2)

- [x] 3.1 `tools/remote-sim`: the step `suspended_wake` pauses the driver process (SIGSTOP), sends `enter_standby` and `exit_standby`, lets the process go on (SIGCONT), and checks the log line of the link, the kept connection and that a run from before the standby sends no more steps. It follows the volume rules and the Dirac Live rules. `tools/remote-sim/README.md` names the step.

## 4. Docs

- [x] 4.1 `docs/ARCHITECTURE.md`: the diagram edge of the link, the link item, the remote run item and the hold items.
- [x] 4.2 `docs/adr/0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md` with its line in `docs/adr/README.md`.
- [x] 4.3 `CHANGELOG.md`, `## [Unreleased]`, `### Fixed`: a sequence, a repeat or a held button ends after a standby that the suspended driver did not see.
- [x] 4.4 `README.md`: checked, no change. It says that standby of the Remote ends a sequence, a repeat and a held button.

## 5. Verification (depends on 1 to 4)

- [x] 5.1 Clippy with all targets and the touched tests by name. Break checks: with a `stop_sends` that does nothing, the new actor tests of the run and the hold fail; with the stop checks of a waiting hold and of a waiting run turned around, the tests of 1.4 for them fail.
- [x] 5.2 `OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 validate --changes --strict --no-interactive`.
- [x] 5.3 The check commands of `README.md`, section "Development", once.
- [ ] 5.4 `tools/remote-sim` with a real receiver, run by the owner: `--only suspended_wake`, then `standby` and `quick_wake`. Ask first. Write the result into design.md (Migration Plan).
- [ ] 5.5 Real Remote, in the next Remote test: a button that wakes the Remote is sent, and a sequence that ran at the standby does not go on.
