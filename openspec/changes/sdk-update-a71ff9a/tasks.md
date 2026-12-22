# Tasks

## 1. Library pin

- [x] 1.1 Pin `ucr-integration` and `ucr-integration-testing` to `a71ff9a3fdde9952fc8aa5c96feb4731eb2d08e1` and `uc_api` to the tag `v0.27.0` in `Cargo.toml`; update `Cargo.lock`.
- [x] 1.2 `THIRD-PARTY-LICENSES.md` from `tools/third-party-licenses.sh`.

## 2. Code (depends on 1)

- [x] 2.1 `media_player::named` reads `stop_send` as a command name of the remote entity. Tests: `a_remote_command_without_a_receiver_command_is_blocked` and the other tests of `src/entities/command/tests.rs` that name `stop_send`.
- [x] 2.2 Test, no code: a `stop_send` for the media player gets 501 and nothing is sent (`a_refused_command_is_not_sent`).

## 3. Tests and test tools (depends on 1)

- [x] 3.1 The feature name `press_and_hold` in `the_remote_entity_gets_press_and_hold_from_the_switch`, `the_manager_passes_press_and_hold_to_the_remote_entity` and `press_and_hold_feature_follows_the_switch`.
- [x] 3.2 `tools/remote-sim`: the `hold` check looks for `press_and_hold`; the long-name warning leaves `EXPECTED_WARNINGS`, its test and the README.

## 4. Docs

- [x] 4.1 `README.md` and `docs/ARCHITECTURE.md`: the feature name `press_and_hold`.
- [x] 4.2 `CHANGELOG.md` under `## [Unreleased]`: "Changed": the feature name and the warning that is gone; "Fixed": `stop_send` of the media player gets 501.

## 5. Verification

- [x] 5.1 The checks of the project context.
- [ ] 5.2 `tools/remote-sim` with a real receiver and `UC_PRESS_AND_HOLD=1`: the `hold` check. Ask first.
