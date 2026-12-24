# Tasks

## 1. Library pin

- [x] 1.1 Pin `ucr-integration` and `ucr-integration-testing` to `8720b135af1c7f1f2d40b4ae9ccb4bfe423cf87e` and `uc_api` to the tag `v0.27.1` in `Cargo.toml`; update `Cargo.lock` for these three crates only.
- [x] 1.2 `THIRD-PARTY-LICENSES.md` from `tools/third-party-licenses.sh`; `--check` passes.
- [x] 1.3 Read the SDK commits `a71ff9a..8720b13`; the design lists each with its effect.

## 2. Code (depends on 1)

- [x] 2.1 `entity_set::sync` calls `redefine` for each entity that stays, without the old configuration; `Synced::redefined` is removed; `Device::sync_entities` and the tests of `src/driver/link.rs` follow the new signature. Tests: `a_new_name_redefines_every_entity` (one `entity_available` per entity at the test Remote), `an_equal_definition_sends_no_entity_available` (none), `the_entities_get_press_and_hold_from_the_switch`.
- [x] 2.2 `PlayerChange::clear_media` is removed with its branches in `PositionFilter::apply`; the test `a_clear_forgets_the_pair`, which only tested it, is removed. Tests: the other tests of `src/driver/position.rs` pass.
- [x] 2.3 The comments on a volume or a mute that is not known in `src/entities/media_player.rs` and `src/entities/output_tests.rs`, and the comment on the environment variables in `src/test_support.rs`.

## 3. Docs (file-disjoint from 2)

- [x] 3.1 `README.md`: the row `UC_INTEGRATION_WEBSOCKET_TOKEN`, the sentence on an invalid `UC_SETUP_TIMEOUT`, the paragraph on who can connect.
- [x] 3.2 ADR 0068 and its line in `docs/adr/README.md`.
- [x] 3.3 `CHANGELOG.md` under `## [Unreleased]`: "Changed": an invalid `UC_SETUP_TIMEOUT`, the messages of one step without a wait; "Added": `UC_INTEGRATION_WEBSOCKET_TOKEN`.

## 4. Verification

- [x] 4.1 `cargo clippy --all-targets` and the touched tests with the setup, link, allocation, entity set and position tests.
- [ ] 4.2 The checks of the project context.
- [ ] 4.3 `tools/remote-sim` with a real receiver: the regression run. Ask first.
- [ ] 4.4 `tools/manual_test.sh` with a real Remote: the setup pages show their texts, and a button press that wakes the Remote reaches the receiver. Ask first.
