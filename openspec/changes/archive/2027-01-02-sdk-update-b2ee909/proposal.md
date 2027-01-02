# Proposal

## Why

The driver depends on `uc_api` itself for a few names of the Integration API (command ids,
entity types, media types). The pin must be kept in step with the one of `ucr-integration` by
hand: with an older pin cargo builds two `uc_api` crates without an error, and the names of the
driver come from the older one. The automatic dependency update also fails on this pin.
`ucr-integration` at `b2ee909` has these names itself (SDK issue #258, PR #264), so the driver
needs no `uc_api` dependency of its own.

## What Changes

- Pin `ucr-integration` and `ucr-integration-testing` to
  `b2ee909974b4c72162dd0050d423b329a0e19903` in `Cargo.toml`; update `Cargo.lock` for these two
  crates only.
- Remove the `uc_api` dependency of the driver from `Cargo.toml`. The crate stays in `Cargo.lock`
  as a dependency of `ucr-integration`.
- The driver takes the names from `ucr-integration`: `MediaPlayerCommand::NAMES` and
  `RemoteCommand::NAMES` for the command ids, `ENTITY_TYPE` of each entity kind for the entity
  ids, and `media::MediaType` for the media type of the media player.
- No behavior changes: the names have the same text as before, so entity ids, answers and log
  lines stay the same.

Integration API messages: none new. Entity features: none new. No change to `config.json`. No
new dependencies. Receiver commands: none new.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `dependency-management`: a new requirement that the driver takes the names of the Integration
  API from `ucr-integration` and has no `uc_api` dependency of its own.

## Impact

- `Cargo.toml`, `Cargo.lock`.
- `src/entities/mod.rs`, `src/entities/media_player.rs`, `src/entities/command/mod.rs`.
- Tests: `src/entities/command/tests.rs`.
- No `CHANGELOG.md` line: a user of the driver notices nothing.
