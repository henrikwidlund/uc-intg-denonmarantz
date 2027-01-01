# Design

## Context

Current State Analysis at commit `01f6d3c`:

- `sound_mode_name` (`src/entities/sensor.rs:349`) gives the list name of the `MS` text with
  `SoundModeList::entry_named` (`src/entities/sensor.rs:357`), else the `MS` text. It is the one
  caller of `entry_named` in the driver and in `tools/remote-sim`.
- After a sleep of the Remote the driver drops the `Avr` (`src/device/actor/connect.rs:378`) and
  builds a new one on the wake, with an empty state. A Remote log of an AVC-A10H shows the `MS`
  event 86 ms after the connect, the `OPSMLALL ?` query after 1.4 s and the complete list of 25
  modes after 8.7 s. In that time the sensor shows the `MS` text.
- The sound mode select and the media player pick a list entry with
  `select_sound_mode_entry` (`src/entities/select.rs:857`), else a group
  (`sound_mode_choice`, `src/entities/select.rs:808`, with `SoundModeGroup::from_list_name` at
  `src/entities/select.rs:816`). `tools/remote-sim/src/checks.rs:4176` uses `from_list_name` to
  find a mode that it can select.
- The library range `808f467..2766165` has 4 commits: `b4c7ffa` adds `SoundModeList::name_for`,
  `04dc539` gives the list name `Dolby Atmos` the group `DolbyDigital`, and `d82ef26` and
  `2766165` are OpenSpec archives. No signature changes.
- `04dc539` also changes `SoundModeList::entry_for`, which `active_sound_mode`
  (`src/entities/select.rs:81`) uses for the current option of the sound mode select and the
  media player: for `DOLBY ATMOS` it gives only an entry with these words, not another entry of
  the Dolby group such as `Dolby Surround`. While the list has no `Dolby Atmos`, the select keeps
  the last option that is in the list. The receiver sends a list for the signal, so this lasts
  only until the list changes.

## Goals / Non-Goals

Goals: the same spelling of a known mode on the sensor right after a wake; a working pick of the
list entry `Dolby Atmos`.

Non-goals: a copy of the sound mode list across connects in the driver; a name for a mode that
the library table does not know before the list arrives; a change of the select or media player
code.

## Decisions

1. **The sensor uses `SoundModeList::name_for`.** It gives the list name with the same words
   first, so a mode in the list shows as before. Its built-in table gives a name before the list
   is known and for `MCH STEREO`, whose list name has other words. The table is in the library
   ([ADR 0003](../../../docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md)),
   which has the proof for each pair.
2. **No copy of the list across connects.** The driver could keep the list of the last connect.
   The owner chose the fix in the library: it needs no state in the driver and also works for
   the first connect after a start of the driver.
3. **The select code stays the library's.** With `2766165`, `from_list_name("Dolby Atmos")` gives
   `DolbyDigital`, so `sound_mode_choice` also sends `MSDOLBY DIGITAL` for that name when the
   current list does not have it, and the sim can pick it (`sound_mode_has_code`). The receiver
   then picks the Dolby mode of the signal, for example Dolby Surround with PCM.

## Risks / Trade-offs

- `name_for` runs for each view of the sensor, as `entry_named` did. It walks the list a few
  times and two small tables of the library and does not allocate
  ([ADR 0037](../../../docs/adr/0037-allocation-tests-guard-hot-paths.md)): the allocation test
  of the library covers `name_for` with a list and with an empty list. The sensor text is built
  as before.
- The sim can now pick `Dolby Atmos` when no other list entry with a code has stereo, movie or
  music in its name, and it no longer skips when the current mode is `Dolby Atmos`: it sets the
  mode back with `MSDOLBY DIGITAL`. That is a sound mode change, as with each other pick of the
  sim.

## Failure Mode Analysis

- [No list yet, a known mode] → the sensor shows the table name.
- [No list yet, a mode that is not known] → the sensor shows the `MS` text, then the list name
  when the list comes.
- [The list has the same words] → the sensor shows the list name, as before.
- [The table name differs from the list name in case] → `name_for` gives the list spelling.
- [The audio information is there] → it is shown first, as before.

## Migration Plan

Verification target: unit tests in `src/entities/output_tests.rs`; the checks of the project
context; a `tools/remote-sim` run against a real receiver, default features.

## Open Questions

None.
