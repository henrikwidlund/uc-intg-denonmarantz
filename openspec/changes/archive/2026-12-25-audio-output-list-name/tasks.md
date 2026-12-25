# Tasks

## 1. Library pin

- [x] 1.1 `Cargo.toml`, `tools/remote-sim/Cargo.toml`: `denon-marantz` (and `denon-marantz-heos` in the sim) at `89c8ee0`; both lock files. The library range `47e9485..89c8ee0` read: `SoundModeList::entry_named`, `entry_for` calls it. The other commits change CI files, the library lock file and the library's OpenSpec archive. No speaker setting or main zone rule changes (ADR 0064, ADR 0070).

## 2. Sensor

- [x] 2.1 `src/entities/sensor.rs`: `sound_mode_name` gives the list name of the `MS` text with `entry_named`; the Audio Output sensor uses it after the audio information; its groups have `Dirty::SOUND_MODES`.
- [x] 2.2 `src/entities/output_tests.rs`: `the_audio_output_sensor_shows_the_list_name_of_the_reported_mode`. Seen to fail with `entry_for` and with the raw text.

## 3. Docs

- [x] 3.1 `CHANGELOG.md` under `## [Unreleased]`, "Changed".

## 4. Verification

- [x] 4.1 Full review rounds by fresh review agents until one finds nothing new.
- [x] 4.2 The checks of the project context.
