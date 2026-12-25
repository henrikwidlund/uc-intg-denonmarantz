# Proposal

## Why

The Audio Output sensor shows the sound mode in two forms. While the receiver has no audio
information (no signal, `Unknown`, or before the first answer), the sensor shows the `MS` text of
the receiver, in capitals (`DOLBY ATMOS`). When the audio information comes (`GetAudioInfo` or
the telnet line `SYSMI`), it shows that text, in normal case (`Dolby Atmos`). The user sees the
same mode change its spelling. The sound mode select already shows the name of
the receiver's sound mode list.

## What Changes

- The `MS` fallback of the Audio Output sensor shows the name of the sound mode list when a name
  has the same words, ignoring ASCII case and extra white space. Without such a name, and
  without a list, it shows the text of the receiver as before. The audio information still comes
  first.
- The library pin moves from `47e9485` to `89c8ee0`, which adds
  `SoundModeList::entry_named`: the lookup with the same words and no group match. The
  existing `entry_for` matches a group too, so it could show another mode of the same group.
  The other commits of the range change CI files, the library lock file and the library's
  OpenSpec archive only.

Integration API messages and entity features: none new, none changed. The sensor value changes
its spelling only.

Receiver commands: none.

No change to `config.json`. No new dependency.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `sensor-entities`: a new requirement for the text of the Audio Output sensor.

## Impact

- `src/entities/sensor.rs`, `src/entities/output_tests.rs`.
- `Cargo.toml`, `Cargo.lock`, `tools/remote-sim/Cargo.toml`, `tools/remote-sim/Cargo.lock`.
- `CHANGELOG.md`.
- `proptest-regressions/entities/group_tests.txt`: the seed of the group test case that found a
  missing group of the sensor.
