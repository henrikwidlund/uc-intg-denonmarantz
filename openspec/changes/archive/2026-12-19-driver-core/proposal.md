# Proposal

## Why

The project adopts OpenSpec on 2026-12-19 (ADR 0001). The driver already has its core behavior:
how it starts, stops and identifies itself, what it logs, what happens at a panic, how stored
receivers become devices with entities, and how `config.json` is read and written. None of it is
specified outside the code, the README and the architecture notes. This change writes that
behavior down as specs and records the decisions behind it as ADRs. It changes no code.

## What Changes

- Specs for the driver core as it is at commit `c1cbe4b`: start and stop, environment variables,
  metadata and version, mDNS announcement; log levels and what the log may hold; the restart of
  one receiver after a panic; the lifecycle of a configured receiver; the format, checks, restore
  rules and merge of `config.json`.
- ADRs 0002 to 0010 and 0042 for the decisions in force.

## Capabilities

### New Capabilities

- `driver-runtime`: start, environment variables, metadata, version, mDNS announcement and stop of
  the driver.
- `logging`: the log level choice, the log layout and what the log may hold.
- `panic-recovery`: what restarts after a panic, how often, and when the driver stops.
- `receiver-lifecycle`: how configured receivers become devices with entities, and how changes,
  removals and found values reach the entities and the store.
- `configuration-store`: the `config.json` format, its compatibility with the Python integration,
  its lenient read, the restore rules and the merge of a setup with the store.

### Modified Capabilities

None.

## Impact

- No code change. No new dependency. `config.json` does not change.
- Integration API: the driver metadata (`get_driver_metadata`), the setup flow messages for the
  log level page, backup and restore, and the WebSocket close code 1001 at a stop.
- Receiver commands: none are sent by the behavior of this change itself.
- Files that implement it: `src/main.rs`, `src/startup.rs`, `src/configuration.rs`, `build.rs`,
  `resources/driver.json`, `Cargo.toml`, `src/logging.rs`, `src/errors.rs`, `src/panics.rs`,
  `src/driver/manager.rs`, `src/driver/entity_set.rs`, `src/device/mod.rs`,
  `src/device/actor/config.rs`, `src/setup/host.rs`, `src/setup/mod.rs`, `src/config_store.rs`,
  `locales/en_US.json`.
