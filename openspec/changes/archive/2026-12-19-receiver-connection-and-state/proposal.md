# Proposal

## Why

The driver already connects to receivers, keeps their state current, runs entity commands, uses
HEOS and sends the media position. This behavior is described only in the code, `README.md` and
`docs/ARCHITECTURE.md`. This backfill writes it down as specs, so that later changes have a
baseline to change, and records the decisions behind it as ADRs. Nothing in the code changes.

## What Changes

- Specs for six capabilities, measured against the code at commit `c1cbe4b`.
- ADRs 0015 to 0023, 0043 and 0044 for the decisions in force behind them.

The specs name the receiver commands that the driver sends on its own, without a user command:
the telnet queries of the start, after a change and after the first value at a connect (read
only), the name queries of the tuner presets and network favorites, also after a raw command
that saves a preset (read only), the signal check queries of the library over telnet (read
only), the power query of the telnet keep-alive (read only), the HTTP reads of the state and the
signal, also one state read when telnet opens again (read only), and the HEOS queries of the
library (read only). Entity commands that change the receiver state (power,
source, sound mode, settings, volume) and the HEOS transport commands (play, pause, stop, next,
previous, repeat, shuffle) are only described as they pass through; the entity specs own them.

Integration API messages used: `entity_command` and its `result` answer, `entity_change`,
`get_entity_states`, `subscribe_events`, `connect`, `disconnect`, `enter_standby` and
`exit_standby` (through `ucr-integration`), and the media player attributes `media_position`,
`media_position_updated_at`, `media_duration`, `repeat` and `shuffle`.

## Capabilities

### New Capabilities

- `receiver-connection`: when the driver connects a receiver, how it connects again, the
  timeouts and the fast tries after a wake-up, and the connection status that the Remote shows.
- `receiver-reads`: how the driver keeps its view of the receiver current: telnet events, the
  reads of the start and after a change, the HTTP reads, the signal check, and the marks for
  what a receiver lacks.
- `command-execution`: what happens to an entity command between the Remote and the receiver:
  parse, answer, wait, time limit, second send and refusals.
- `entity-state`: which entity states the Remote gets and when, and which values stay while the
  start of a connection answers.
- `heos`: HEOS on receivers that have it: what the media player shows and which commands go to
  HEOS.
- `media-position`: the position pair of the media player, so that the progress bar on the
  Remote is right and does not jump.

### Modified Capabilities

None.

## Impact

- No code change. No new dependency.
- `config.json` does not change. The specs describe values that the driver already stores:
  `info` with the web interface port, `missing`, the absent values in `probe`, and the names of
  the tuner presets and network favorites. A file written by an older driver or by the Python
  integration loads as before.
- Code that implements the capabilities: `src/device/actor/` (`connect.rs`, `state.rs`,
  `command.rs`, `config.rs`, `heos_player.rs`), `src/device/discovery.rs`,
  `src/device/commands.rs`, `src/device/heos.rs`, `src/device/mod.rs`, `src/driver/link.rs`,
  `src/driver/position.rs`, `src/driver/handlers.rs`, `src/errors.rs`, `src/entities/mod.rs`,
  `src/entities/media_player.rs` and `src/config_store.rs` (the signal check time, the missing
  sources and the web interface port).
