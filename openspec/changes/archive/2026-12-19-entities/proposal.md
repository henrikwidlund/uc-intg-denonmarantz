# Proposal

## Why

The driver already has these entities and their behavior; this change writes them down as specs
on the day the project adopts OpenSpec (ADR 0001). The entities are what a Remote user sees and
uses: which entities a receiver gets, what each one shows and what each command sends to the
receiver. Until now this was described only in the code, `README.md` and `docs/ARCHITECTURE.md`.

## What Changes

No code changes. The specs describe the behavior at commit `c1cbe4b`:

- Which entities, simple commands and UI page buttons a receiver gets, and their ids, names and
  order.
- The media player: features, volume scale, volume steps, sources, sound modes, simple commands,
  raw text and media information.
- The remote entity: simple commands, UI pages, button mapping, repeat, sequences and delays, and
  how a run ends.
- Press-and-hold of the remote entity behind `UC_PRESS_AND_HOLD`.
- The selects, sensors, switches and numbers: which exist, their options and values, and their
  commands.

Integration API messages and features used: `available_entities`, `entity_change`,
`entity_command` and its `result`; media player features such as `volume_up_down`,
`select_source`, `select_sound_mode`, `channel_switcher`, `media_position`; remote features
`send_cmd`, `on_off`, `toggle` and `stop_send`; select, sensor, switch and number commands
(`select_option`, `select_next`, `on`, `off`, `toggle`, `set_value`, `increment`, `decrement`).

Receiver commands: telnet and HTTP commands through the `denon-marantz` library, and HEOS commands
for the transport keys. Commands that change the receiver state: power, volume, mute, source,
sound mode, every select option, every switch and number, and most simple commands. Raw text that
the user sends goes to the receiver as it is.

## Capabilities

### New Capabilities

- `entity-set`: which entities a receiver gets, their ids, names and send order.
- `media-player`: the media player entity, its features, commands and attributes.
- `remote-entity`: the remote entity, its simple commands, UI pages and command runs.
- `press-and-hold`: held buttons of the remote entity.
- `select-entities`: the selects, their options and commands.
- `sensor-entities`: the sensors, their names, values and units.
- `switch-entities`: the switches and their commands.
- `number-entities`: the bass and treble numbers and their commands.

### Modified Capabilities

None.

## Impact

- Code: none. The behavior lives in `src/entities/` (kinds, definitions, attributes, command
  parse), `src/driver/entity_set.rs` (add, remove, redefine), `src/driver/handlers.rs` (command
  handlers), `src/device/commands.rs` (commands on the receiver), `resources/commands.tsv` and
  `resources/remote_ui.json`.
- `config.json`: not changed. The entity set reads the stored receiver values and setup options.
- Dependencies: none new.
- ADRs: 0024 to 0028 and 0045.
