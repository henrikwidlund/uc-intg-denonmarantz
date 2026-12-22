# Proposal

## Why

`ucr-integration` at `a71ff9a` implements Integration API 0.21.1 and uses `uc_api` 0.27.0. With
this `uc_api` the press-and-hold feature of the remote entity has the name `press_and_hold`,
the name of Integration API 0.22; before it was `stop_send`. A Remote with Integration API 0.22
sends the press-and-hold messages only to an entity with the new name. On the old pin,
`UC_PRESS_AND_HOLD` would turn on a feature that such a Remote does not know.

## What Changes

- Pin `ucr-integration` and `ucr-integration-testing` to
  `a71ff9a3fdde9952fc8aa5c96feb4731eb2d08e1` and `uc_api` to the tag `v0.27.0` in `Cargo.toml`;
  update `Cargo.lock`. The library needs this `uc_api` tag, and the driver names `uc_api`
  itself.
- Brought by the pin without driver code: with `UC_PRESS_AND_HOLD`, the remote entity has the
  feature `press_and_hold`. The tests, the `hold` check of `tools/remote-sim` and the docs name
  it.
- Brought by the pin without driver code: the library does not warn about simple command names
  over 20 characters. The Integration API allows 60 from version 0.20.2 on.
  `tools/remote-sim` does not list this warning as expected.
- Brought by the pin without driver code: the driver reports Integration API 0.21.1 in its
  driver version.
- `uc_api` 0.27.0 has `stop_send` as a command id of the media player. The library answers a
  `stop_send` for the media player with 501 and does not pass it to the driver (before: OK and
  a log line). `send_cmd` of the remote entity with the name `stop_send` is answered OK as
  before: `media_player::named` reads it as a command name of the remote entity.

Integration API messages: none new; `entity_command` with `send_cmd` and `stop_send` of the
remote entity is handled as before. Entity features: `press_and_hold` of the remote entity, only with
`UC_PRESS_AND_HOLD`. No change to `config.json`. No new dependencies. Receiver commands: none
new.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `press-and-hold`: "Press-and-hold is off by default" names the feature `press_and_hold`.
- `remote-entity`: "Without press-and-hold, stop_send is not supported" names the feature
  `press_and_hold`.
- `media-player`: "A command name of the remote entity is not sent as text": `stop_send` of the
  media player gets 501.

## Impact

- `Cargo.toml`, `Cargo.lock`, `THIRD-PARTY-LICENSES.md` (the `uc_api` version).
- `src/entities/media_player.rs` (`named`).
- Tests: `src/driver/entity_set.rs`, `src/driver/manager/tests.rs`, `src/driver/handlers/tests.rs`,
  `src/entities/remote.rs`, `src/entities/command/tests.rs`.
- `tools/remote-sim/src/checks.rs` (`hold`, `EXPECTED_WARNINGS`), `tools/remote-sim/README.md`.
- `README.md`, `docs/ARCHITECTURE.md`, `CHANGELOG.md`.
