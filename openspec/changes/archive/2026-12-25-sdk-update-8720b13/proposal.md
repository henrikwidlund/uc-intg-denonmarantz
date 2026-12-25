# Proposal

## Why

`ucr-integration` at `8720b13` has fixes and features from 15 commits after the pinned
`a71ff9a`. Four of them change what a user or a developer of the driver sees: an invalid
`UC_SETUP_TIMEOUT` does not stop the driver, the token of a driver on a computer can come from
`UC_INTEGRATION_WEBSOCKET_TOKEN`, several messages of one step reach the Remote without a wait
of about 40 ms, and the library sends nothing for an entity definition that did not change.
With the last one, the driver's own compare of entity definitions does the same work twice.

## What Changes

- Pin `ucr-integration` and `ucr-integration-testing` to
  `8720b135af1c7f1f2d40b4ae9ccb4bfe423cf87e` and `uc_api` to the tag `v0.27.1` in `Cargo.toml`;
  update `Cargo.lock` and `THIRD-PARTY-LICENSES.md`. The library needs this `uc_api` tag, and
  the driver names `uc_api` itself.
- Brought by the pin without driver code: a `UC_SETUP_TIMEOUT` that is not a whole number of
  seconds is logged as an error and counts as not set. Before, the driver did not start. New
  ADR 0068 supersedes the one sentence of ADR 0012 that says so.
- Brought by the pin without driver code: with `UC_INTEGRATION_WEBSOCKET_TOKEN`, a client must
  send that token before it can use the driver. Without the variable, nothing changes.
- Brought by the pin without driver code: the connections of Remotes have `TCP_NODELAY`; the
  setup pages carry the language of the user and English only; a 503 for an entity of a
  receiver that the driver reported as unreachable has the text code `DEVICE_UNREACHABLE` in
  place of `SERVICE_UNAVAILABLE`, with the same status code and message; the driver asks a
  Remote for its language again at each `connect` and at each end of a standby.
- `entity_set::sync` calls `redefine` for each entity that stays and does not build and compare
  the old definition itself: the library sends no `entity_available` for an equal definition.
  `Synced::redefined`, which only tests read, is removed.
- `PlayerChange::clear_media` is removed. No production code set it: the driver never clears
  the media of the media player as a whole.
- The comments that say the library cannot send a volume or a mute of `null` are corrected.
  The library can withdraw both from `8dd17cb` on. The driver still leaves a value that is not
  known out, so the Remote keeps its last value.

Integration API messages: none new from the driver code. The library sends
`get_localization_cfg` more often and answers `auth` when a token is set. Entity features: none
new. No change to `config.json`. No new dependencies. Receiver commands: none new.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `driver-runtime`: an invalid `UC_SETUP_TIMEOUT` does not stop the start; a token from
  `UC_INTEGRATION_WEBSOCKET_TOKEN` is required from each client.
- `entity-set`: "A changed configuration updates the entity list" gets a scenario for an equal
  definition.
- `media-position`: "A pair that shows nothing new is not sent" does not name a clear of the
  media.

## Impact

- `Cargo.toml`, `Cargo.lock`, `THIRD-PARTY-LICENSES.md` (the `uc_api` version).
- `src/driver/entity_set.rs` (`sync`, `redefine_kind`, `redefine`, `Synced`),
  `src/driver/manager.rs` (`sync_entities`), `src/driver/position.rs` (`apply`),
  `src/entities/media_player.rs` (`PlayerChange`, a comment).
- Tests: `src/driver/entity_set.rs`, `src/driver/link.rs`, `src/driver/position.rs`,
  `src/entities/output_tests.rs` (a comment), `src/test_support.rs` (a comment).
- `README.md`, `docs/adr/0068-an-invalid-setup-timeout-does-not-stop-the-driver.md`,
  `docs/adr/README.md`, `CHANGELOG.md`.
