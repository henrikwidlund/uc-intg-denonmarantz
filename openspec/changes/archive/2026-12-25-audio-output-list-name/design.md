# Design

## Context

`value` in `src/entities/sensor.rs` builds the Audio Output sensor (`SensorKind::SoundMode`)
from `SignalState::audio_sound` and falls back to `ZoneState::sound_mode`. The library sets
`audio_sound` from the answer to `GetAudioInfo` and from the telnet line `SYSMI`, in the case
that the receiver uses there (`Dolby Atmos`). `sound_mode` is the `MS` text, in capitals. The
sound mode select maps the `MS` text to a list entry with `SoundModeList::entry_for`
(`src/entities/select.rs`, `active_sound_mode`). The Python integration gives the name, the unit
and the kind of value of the sensor; the spelling of the fallback is the driver's own.

## Goals / Non-Goals

Goals: one spelling for a mode on the sensor when the receiver has a sound mode list.

Non-goals: a change of the select, of the media player sound mode or of the audio information
text; a name for a receiver without a list (HTTP mode before a list, older receivers).

## Decisions

1. **The fallback uses `SoundModeList::entry_named`.** It finds the entry whose name has the same
   words, ignoring ASCII case and white space. `entry_for` is not used: with no such name it
   returns the first entry of the same group, and a sensor must show the mode that the receiver
   reports, not another mode of its group. The lookup is in the library
   ([ADR 0003](../../../docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md)).
2. **The audio information stays first.** It is the text that the receiver shows itself, and it
   is in normal case already.
3. **A list read sends the sensor again.** Its groups (`groups` in `src/entities/sensor.rs`) have
   `Dirty::SOUND_MODES`, so a list that comes after the `MS` text changes the shown text.
4. **A text without a list name stays as the receiver sends it.** For example `MCH STEREO`, where
   the list has `Multi Ch Stereo`: the words differ, so no name is guessed.

## Risks / Trade-offs

- A name that is in more than one category of the list (Movie, Music, Game) gives the first
  entry. The names are the same, so the shown text is the same.
- The lookup runs for each view of the sensor. It walks the list (about 40 entries) and does not
  allocate; the sensor text is built as before
  ([ADR 0037](../../../docs/adr/0037-allocation-tests-guard-hot-paths.md)).

## Failure Mode Analysis

- [The list has no entry with the same words] → the sensor shows the `MS` text, as before.
- [No list yet] → the sensor shows the `MS` text, as before.
- [The list comes after the `MS` text] → the sensor shows the list name.
- [The audio information is empty] → the sensor shows the list name of the `MS` text.

## Open Questions

None.
