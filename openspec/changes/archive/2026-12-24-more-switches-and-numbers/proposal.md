# Proposal

## Why

A user asked for switch entities that control the subwoofer. Today the subwoofer, and most other
on/off sound settings, can only be changed with simple commands of the remote entity: they show
no state, and they cannot be used as a switch in an activity or on a page of the Remote. The same
holds for the levels that go with them: only bass and treble are numbers.

## What Changes

- 15 new switch entities: Subwoofer, Subwoofer Level Adjust, Cinema EQ, Loudness Management,
  Speaker Virtualizer, Neural:X, Center Spread, Audyssey LFC, Graphic EQ, Headphone EQ, Dialog
  Level Adjust, Front Height, Auto Flag Detect, Tactile Transducer and IMAX Subwoofer Mode. The
  sensors Dialog Level Adjust, Front Height and Auto Flag Detect stay.
- 10 new number entities: Subwoofer 1 Level to Subwoofer 4 Level, Dialog Level, Center Level,
  Dialog Control, LFE Level, Bass Sync and Audio Delay. The sensors Dialog Level and Audio Delay
  stay.
- The level number of subwoofer 2, 3 or 4 is offered only after the receiver reported a level for
  that subwoofer or a higher one. The driver stores the highest one.
- A stored configuration of a configured receiver that the driver has loaded, which lacks a value
  the driver learned from the receiver (the reported subwoofer, the answered queries, the reported
  quick select count or a newer probe result), for example after a backup restore, keeps the value
  of the driver: no
  entity is removed, and `config.json` gets the value again. Before, the quick select count and
  the probe result stayed lower until the driver started again.
- A number has its own range, step and unit. Bass and treble keep theirs.
- Before a subwoofer level change the driver turns Subwoofer Level Adjust on, and before a dialog
  level change Dialog Level Adjust, only when the receiver has reported it off. A receiver that
  does not report the setting gets only the level change.
- In telnet mode the driver asks the center level, the dialog control, the LFE level and the bass
  sync once per connection, after the answers of the start are in, and does not wait for the
  answers: some receivers never answer one of them, and the start must not get slower. The number
  of such a value is offered only after the receiver has answered its query once. The driver
  stores the answered queries.
- On a new connection these four numbers keep the value that the Remote has until the receiver
  reports the value, while the entities are available, also in standby (ADR 0060).
- While a receiver with Dirac Live has an active filter, or has not reported its selected filter
  yet, the driver sends no command that changes a speaker setting: subwoofer off, the subwoofer
  levels and Subwoofer Level Adjust, the channel levels and the center level, front height, the
  surround back mode, bass sync, the dialog level and Dialog Level Adjust. The effect speaker
  selection and the tactile channel are always sent. The filter also counts as not reported
  for a short time after a speaker preset change, after a filter slot select of the driver,
  after a main zone power on after the start, after a command of the driver after the start
  that can turn the main zone on, and after a telnet reconnect, until the
  receiver has answered a new filter query. This holds for the switches, the numbers,
  the simple commands and text that the user sends. The answer is OK and the log has the reason
  at info level. A receiver changes its speaker settings only after a warning in its own menu
  while a filter is active; after subwoofer off, a Denon AVC-A10H reports all Dirac Live filter
  slots as empty and ignores a filter selection, until the receiver is powered off and on again
  (ADR 0061). In HTTP mode the filter is never known, so a receiver with Dirac Live never gets
  these commands there. `tools/remote-sim` has the same rule from its own read of the receiver,
  and never sends subwoofer off while a filter slot holds a filter. Before, the simple commands
  and the text were always sent. A receiver without Dirac Live is not affected.
- Not part of this change: InstaPrevue, Panorama, Effect, the tactile channel (`CVTTR`) and the
  balance (the library has no query for it). The receiver has one on/off setting for all
  subwoofers, so there is one Subwoofer switch.

Integration API: the entity types `switch` (features `on_off`, `toggle`; commands `on`, `off`,
`toggle`) and `number` (commands `set_value`, `increment`, `decrement`; options `min`, `max`,
`step`, `decimals`, `unit`), as today. No message is new.

Receiver commands (telnet, or the same text over HTTP while telnet is not open):

- Read only: `PSCLV ?`, `PSDIC ?`, `PSLFE ?`, `PSBSC ?`, once per connection after the start
  has ended. The other values are read today.
- **Change the receiver state:** `PSSWR ON/OFF` or `CVSW ON/OFF`, `PSSWL ON/OFF`,
  `PSCINEMA EQ.ON/OFF`, `PSLOM ON/OFF`, `PSSPV ON/OFF`, `PSNEURAL ON/OFF`, `PSCES ON/OFF`,
  `PSLFC ON/OFF`, `PSGEQ ON/OFF`, `PSHEQ ON/OFF`, `PSDIL ON/OFF`, `PSFH:ON/OFF`, `PSAFD ON/OFF`,
  `SSTTR ON/OFF`, `PSIMAXSWM ON/OFF`; `PSSWL`, `PSSWL2`, `PSSWL3`, `PSSWL4`, `PSCLV`, `PSDIL`,
  `PSDIC`, `PSLFE`, `PSBSC` and `PSDELAY`, each with a value, `UP` or `DOWN`. None changes the
  volume of the main zone.

`config.json`: two new optional values of a receiver. `reported_subwoofers` (a whole number from 1
to 4, the highest subwoofer for which the receiver reported a level) is written only after the
receiver reported a level. `answered_queries` (a list of query texts, for example `["PSLFE ?"]`:
the queries of center level, dialog control, LFE level and bass sync that the receiver has
answered) is written only after the first answer. A file without them loads, and the Python
integration ignores them, as the other values that the driver adds. No stored value changes its
meaning.

No new dependencies. Existing entity ids and names do not change.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `switch-entities`: new requirements "The switches of the sound settings" and "The subwoofer
  switch covers both forms of the setting".
- `number-entities`: the set, step and larger step requirements speak of the step of the number.
  The two step requirements get the titles "One step of the number needs no known value" and "A
  larger step needs a known value".
  New requirements: "The numbers of the sound settings", "A subwoofer level number needs a
  reported subwoofer", "A number of a value that a receiver may never answer needs a stored
  answer", "A number that is asked after the start keeps its value on a new connection", "A
  subwoofer or dialog level change turns its level adjust on" and "A value outside the range that
  the receiver lists is not sent".
- `configuration-store`: "A setup save keeps learned values and ids" names the higher reported
  subwoofer and the answered queries. New requirements: "The highest reported subwoofer is stored
  and only grows", "The answered queries are stored and only grow" and "A stored configuration
  that lacks a learned value keeps it".
- `receiver-lifecycle`: "Values found on the receiver are stored" and "Older found values count
  only in part" name the highest reported subwoofer and the answered queries.
- `receiver-reads`: new requirement "Four sound values are asked once after the start".
- `entity-state`: "Known values stay while the start answers" names the four numbers that keep
  their value after the start.
- `setup-flow`: "A setup replaces the receivers only when it ends with one" says that a restored
  receiver that is configured keeps its learned values.
- `test-conventions`: "Allocation tests fail above their limits" has the new byte limit of
  `alloc_update_path` and a scenario for `alloc_sound_settings_update`.
- `remote-simulator`: new requirements "The sound number check steps the LFE level and the audio
  delay and sets them back" and "The sound number check changes a number only from the value of
  the receiver".
- `command-execution`: "Commands that cannot be done now are not sent" names the number step
  above one step of the number and the number value outside the listed range. New requirement
  "Speaker settings are not changed while a Dirac Live filter is active".
- `switch-entities`: also the new requirement "A switch of a speaker setting is not changed while
  a Dirac Live filter is active".
- `number-entities`: also the new requirement "A number of a speaker setting is not changed while
  a Dirac Live filter is active".
- `remote-entity`: "Commands with a receiver form send the reported form" and "Raw text reaches
  the receiver, and saved names are read again" name the speaker setting rule.
- `media-player`: "Simple commands and text reach the receiver" names the speaker setting rule.
- `receiver-reads`: also the new requirement "The Dirac Live filter is read again when the main
  zone goes on".
- `remote-simulator`: also the new requirements "The tool does not turn the subwoofers off while a
  Dirac Live slot holds a filter" and "The tool does not change a speaker setting while a Dirac
  Live filter is active".

## Impact

- `src/entities/mod.rs` (kinds), `src/entities/switch.rs`, `src/entities/number.rs`,
  `src/device/discovery.rs` (`LATE_QUERIES` and the ask after the start), `src/device/state.rs`
  (the state group of Audyssey LFC).
- `src/device/mod.rs`, `src/device/actor/state.rs` and `src/driver/link.rs` (the `keep_late` mark
  of a send).
- `src/config_store.rs` (`reported_subwoofers`, `answered_queries`), `src/device/actor/config.rs`
  and `src/device/actor/state.rs` (the actor stores a higher reported subwoofer and a new answered
  query), `src/driver/manager.rs`
  (the device manager keeps the learned values of a stored configuration that lacks them),
  `src/setup/mod.rs` (the new field and a
  comment).
- Tests in `src/entities/group_tests.rs`, `src/entities/alloc_tests.rs`,
  `src/entities/number.rs`, `src/entities/mod.rs`, `src/entities/output_tests.rs`,
  `src/entities/command/tests.rs`, `src/device/command_tests.rs`,
  `src/device/actor/command_tests.rs`, `src/device/actor/config_tests.rs`, `src/config_store.rs`,
  `src/setup/tests.rs`, `src/driver/manager/tests.rs`; the test configuration in
  `src/test_support.rs`; golden files `src/entities/golden/telnet_denon.json` and
  `telnet_marantz.json`.
- `tools/remote-sim`: the new switches are compared with the receiver (`src/oracle.rs`), and the
  new check `sound_number_steps` steps the LFE level and the audio delay and sets them back
  (`src/checks.rs`, `src/restore.rs`, `src/main.rs`, `README.md`).
- `tools/manual_test.sh`: the prompt with the entity counts.
- The speaker setting rule: `src/speaker_text.rs` (new, the list), `src/entities/speakers.rs`
  (new, the check), `src/entities/switch.rs`, `src/entities/number.rs`,
  `src/entities/simple_commands.rs`, `src/device/commands.rs` (toggle, simple command and text,
  and the mark around a command that selects a preset or a filter slot or that can turn the main
  zone on after the start),
  `src/device/actor/command.rs` (the log level, and the filter read after a command), `src/device/actor/state.rs` (the filter is read
  again when the main zone goes on and while its mark is set, the mark at a reported speaker
  preset change, at lost changes and at a main zone power on after the start, not at the first
  report of a connection),
  `src/device/actor/connect.rs` (the mark when the telnet link drops, the filter read at the end
  of the start),
  `src/device/actor/mod.rs`, `src/device/discovery.rs` (`ask_wait`), `src/main.rs` (the
  module `speaker_text`); tests in `src/device/command_tests.rs`,
  `src/device/actor/command_tests.rs` and `src/device/actor/state_tests.rs`;
  `tools/remote-sim/src/subwoofer.rs` (new), `src/checks.rs` and `src/restore.rs` of the tool.
- `README.md`, `CHANGELOG.md`, `docs/ARCHITECTURE.md`.
- A receiver in telnet mode gets up to 25 more entities on the Remote. HTTP mode gets none: its
  reads do not give these values.
