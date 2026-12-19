# Design

## Context

Current State Analysis, measured at commit `c1cbe4b`:

- Entity kinds: `EntityKind` (`src/entities/mod.rs:196`) with the media player, the remote entity
  and the `SelectKind`, `SensorKind`, `SwitchKind` and `NumberKind` values.
- `EntityKind::every` (`src/entities/mod.rs:207`) gives the kinds in a fixed order; `has` (`:223`)
  asks `available` of each kind. Entity ids and names: `write_entity_id` and `entity_name` in the
  same file.
- `src/driver/entity_set.rs`: `add_entities` (`:75`) adds the entities of a receiver; `sync`
  (`:117`) removes, adds and redefines when the configuration changes.
- The device actor builds the attributes of all kinds in kind order (`build_changes`,
  `src/device/actor/state.rs:708`). The library builds the list of available entities and the
  answers with all entity states itself.
- Command handlers (`src/driver/handlers.rs`) parse each command with `EntityCommand::parse`
  (`src/entities/command/mod.rs:104`) and queue it to the device actor; the actor runs it in
  `src/device/commands.rs`.
- Media player: `src/entities/media_player.rs` (`entity`, volume scale `level` and
  `receiver_volume`, raw text limit `MAX_RAW_LEN`, `named`, `parse`, `attributes`).
- Remote entity: `src/entities/remote.rs` (limits `MAX_REPEAT`, `MAX_DELAY_MS`, `MAX_SEQUENCE`;
  hold paces `HOLD_LEVEL_PACE`, `HOLD_CURSOR_PACE`; `entity`, `hold_pace`, `parse_held`, `parse`,
  `limit_repeat`).
- Simple commands: `resources/commands.tsv`, typed calls in
  `src/entities/simple_commands/typed/group_a.rs` to `group_d.rs`, toggles (`toggle_of`) and
  level steps (`is_level_step`) in `src/entities/simple_commands.rs`. `supported` (`:148`) filters
  by protocol, brand, quick select slot, feature and the lines the receiver offers.
- `resources/remote_ui.json`: the UI pages of each brand and the button mapping.
- Press-and-hold switch: `UC_PRESS_AND_HOLD` in `src/configuration.rs:20`. Repeat:
  `repeat_action` and `repeat_pace` (`src/device/commands.rs:111`); remote runs: `run_steps`
  (`:65`); `volume_steps` and `simple_run` in the same file.
- Golden files of the entity definitions: `src/entities/golden/*.json`, compared in
  `src/entities/output_tests.rs:651`.

## Goals / Non-Goals

**Goals:**

- Write down the behavior of the entities as it is, so later changes have a base to change.
- Record the decisions behind the entity set, the simple commands, the remote runs, the sequence
  repeat, press-and-hold and the send order (ADRs 0024 to 0028 and 0045).

**Non-Goals:**

- No change of behavior or code.
- How commands reach the receiver, how states are kept during a connect, HEOS and the media
  position: these are in the change `receiver-connection-and-state`.
- How the setup finds the Dirac and tuner defaults: this is in the change `receiver-setup`.

## Decisions

### A receiver gets only what it has

The entity set, the simple commands and the UI page items follow the feature list and
`CommApiVers` of `Deviceinfo.xml`, the brand, the probe, the Dirac and tuner options and the
connection mode. The button mapping is the same for every receiver. A receiver that tells nothing
loses nothing for that reason. See
`docs/adr/0024-a-receiver-gets-only-what-it-has.md`. Alternative: the same set for every receiver,
as in the Python integration.

### Simple commands are typed library calls

Each table entry runs a typed call or a toggle of `denon-marantz`; an entry without one is not
supported, and the table text is not sent. Raw text is only for text that the user sends. See
`docs/adr/0025-simple-commands-are-typed-library-calls.md`. Alternative: send the table text.

### Remote runs end at the next command

A run of more than one step runs in the background; a new command that the driver takes,
standby when no other Remote uses the receiver, a failed step or a closed connection end it;
`stop_send` answers 501 without press-and-hold. See
`docs/adr/0026-remote-runs-end-at-the-next-command.md`. Alternative: `stop_send` always.

### A repeated sequence repeats as a whole

`[A, B]` twice is `A B A B`. See `docs/adr/0045-a-repeated-sequence-repeats-as-a-whole.md`.
Alternative: `A A B B`.

### Press-and-hold is off by default with a measured pace

See `docs/adr/0027-press-and-hold-is-off-by-default-with-a-measured-pace.md`. Alternatives: on
by default, 50 ms, 300 ms.

### Entities go out media player first

Kind order inside a receiver; library order for library answers. See
`docs/adr/0028-entities-go-out-media-player-first.md`. Alternative: a global order on all paths.

### Bounds

| Bound | Value | When exceeded |
|---|---|---|
| Repeat of `send_cmd` and `send_cmd_sequence` | 20 | used as 20; 4 counts as 1 |
| Commands in a sequence | 100 | answered with 400, nothing sent |
| Delay between commands | 5 s | used as 5 s |
| Raw text | 28 printable ASCII characters | answered with 501, nothing sent |
| Hold pace, volume and level steps | 100 ms per receiver step | the next repeat waits for the send |
| Hold pace, cursor keys | 200 ms | as above |
| Quick select slots | 5 when not listed, at most 6; none when the receiver lists 0 and reports none | more slots are not offered |
| Tuner presets | 56 | not offered |
| Bass and treble | -6 dB to 6 dB | a set value is moved into the range |

## Risks / Trade-offs

Failure Mode Analysis (entities and messages the Remote gets, commands that change the receiver
state, the volume):

- [A receiver lists a feature it does not have] → the button sends a command that the receiver
  ignores; nothing breaks.
- [A configuration change removes an entity the user configured] → the Remote shows it as
  unavailable; the README tells the user to remove it.
- [An entity definition changes by mistake] → the golden files fail in the unit tests.
- [A held volume button repeats too fast] → the pace waits for the send before it, so at most
  one send is in flight; the receiver does not queue steps.
- [The release of a hold is lost] → a new command, standby, a lost connection or a failed send
  ends the repeat; the library also ends a hold itself after 300 ms without requests.
- [Many key presses while the receiver is slow] → the start of a hold can be refused; see
  `press-and-hold` "A hold that is refused or fails does not repeat" and "A refused hold still ends
  the earlier hold".
- [A volume above the receiver scale] → see `media-player` "The volume uses a 0 to 100 scale".
- [A long remote run after the user changed their mind] → the next command ends it.
- [Raw text with control characters] → refused with 501, nothing sent.
- [A table entry without a typed call] → not supported; a unit test fails for such an entry.

## Migration Plan

None: this change records behavior that exists. Verification target: the unit tests and
end-to-end tests listed in `tasks.md`, with default features; the `tools/remote-sim` checks
`entities`, `remote_ui`, `remote_commands`, `simple_commands`, `selects`, `select_sweep`,
`extra_entities`, `volume`, `volume_step`, `sound_mode` and `hold` with a real receiver.

## Open Questions

None. The remote entity offers `channel_up` and `channel_down` as simple commands on every
receiver (`BUTTON_COMMANDS`, `src/entities/remote.rs:154`), also on a receiver without a tuner,
while the media player has the channel switcher feature only with a tuner. The specs match the
code.
