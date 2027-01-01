# Proposal

## Why

After each wake of the Remote, the Audio Output sensor shows the sound mode in capitals for about
9 s (`STEREO`), then in normal case (`Stereo`). The driver connects again after a wake and starts
with an empty sound mode list. The receiver sends the `MS` text at once, but the list comes in
many telnet lines and is complete only about 9 s after the connect. Until then the sensor has no
list name and shows the `MS` text.

Picking the list entry `Dolby Atmos` in the sound mode select or the media player fails: the
library has no select code for that list name.

## What Changes

- The library pin moves from `808f467` to `2766165`. It adds `SoundModeList::name_for`: the list
  name with the same words as the `MS` text, else the name of a built-in table of 11 modes that
  were seen on a receiver (for example `STEREO` → `Stereo`, `MCH STEREO` → `Multi Ch Stereo`),
  also without a list. It gives the list entry `Dolby Atmos` the select code `DOLBY DIGITAL`.
  `entry_for` no longer finds another Dolby entry for `DOLBY ATMOS`, so the sound mode select
  keeps its last option until the list changes. The other commits of the range are the
  OpenSpec archives of the library.
- The `MS` fallback of the Audio Output sensor uses `name_for`. A text that the list and the
  table do not know stays as the receiver sends it.
- `MCH STEREO` shows `Multi Ch Stereo`, the name of the list.

Integration API messages and entity features: none new, none changed. The sensor value changes
its spelling only.

Receiver commands: none new. The pick of the list entry `Dolby Atmos` sends `MSDOLBY DIGITAL`,
which changes the sound mode of the receiver. The select and media player code of the driver does
not change.

No change to `config.json`. No new dependency.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `sensor-entities`: the text of the Audio Output sensor for a mode whose list name has other
  words, and a new requirement for the name of a known mode, also before the sound mode list is
  known.

## Impact

- `src/entities/sensor.rs`, `src/entities/output_tests.rs`, `src/device/actor/state_tests.rs`.
- `Cargo.toml`, `Cargo.lock`, `tools/remote-sim/Cargo.toml`, `tools/remote-sim/Cargo.lock`.
- `CHANGELOG.md`.
