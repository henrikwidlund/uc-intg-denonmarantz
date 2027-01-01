# Tasks

## 1. Library pin

- [x] 1.1 `Cargo.toml`, `tools/remote-sim/Cargo.toml`: `denon-marantz` (and `denon-marantz-heos` in the sim) at `2766165`; both lock files. The library range `808f467..2766165` read: `SoundModeList::name_for`, the select code of `Dolby Atmos`, `entry_for` without a group match for `DOLBY ATMOS`, OpenSpec archives. The library test `a_sound_mode_of_the_list_is_selected_with_its_code` covers the `Dolby Atmos` fix; the driver does not test it again. No speaker setting or main zone rule changes (ADR 0064, ADR 0070).

## 2. Sensor

- [x] 2.1 `src/entities/sensor.rs`: `sound_mode_name` gives `SoundModeList::name_for` of the `MS` text, else the `MS` text; its doc comment says so.
- [x] 2.2 `src/entities/output_tests.rs`: `the_audio_output_sensor_shows_the_list_name_of_the_reported_mode` expects `Multi Ch Stereo` for `MCH STEREO`, a table name without a list, and the `MS` text for a mode that is not known. `src/device/actor/state_tests.rs`: `the_sound_mode_select_keeps_the_last_mode_that_is_in_the_list` waits for the sensor text `Dolby Atmos`. Both seen to fail with `entry_named`.

## 3. Docs

- [x] 3.1 `CHANGELOG.md` under `## [Unreleased]`: the sensor name right after a wake, `Multi Ch Stereo`, and the pick of `Dolby Atmos`.

## 4. Verification

- [x] 4.1 Full review rounds by fresh review agents until one finds nothing new.
- [x] 4.2 The checks of the project context.
- [x] 4.3 `tools/remote-sim --only sound_mode,suspended_wake` against a real receiver: the sound mode pick and the wake still pass. Run 1798801156: PASS; `sound_mode` started on `Dolby Atmos` and set it back.
