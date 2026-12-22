# Design

## Context

Current State Analysis, measured against commit `965d3bd`.

How a change reaches the Remote today:

1. The library reports a `Change { setting, zone }`. `DenonActor::changed`
   (`src/device/actor/state.rs:766`) calls `schedule_emit_for` (`:473`).
2. `setting_parts` (`:667`) knows only three settings: `Volume`, `Muted` and `NowPlaying`. They
   set bits in `dirty_part`. Each of the other 64 settings of the library sets `dirty_full`.
3. 50 ms after the first change, `flush_emit` (`:341`) calls `emit_kinds` (`:191`).
   With `dirty_full` it builds all entities.
4. The link (`src/driver/link.rs:75`, `apply`) drops each value that is equal to the last sent
   one and gives the rest to the library.

Counts:

- A receiver with all features has 71 entities: 1 media player, 1 remote, 17 selects, 44
  sensors, 6 switches, 2 numbers (`src/entities/mod.rs:77-203`).
- A build of all entities takes up to 360 allocations and 31 400 bytes
  (`src/entities/alloc_tests.rs:102`). A volume step takes up to 3 allocations and 540 bytes
  (`:135`).
- The library has 67 settings (`Setting` in `denon-marantz-proto`, `src/state.rs:58`, pinned
  revision `95465f5`). The entities show 34 of them. A change of one of the other 33, for example
  a channel level, also builds all 71 entities.
- The media player builds the source list and the sound mode list in every full build
  (`src/entities/media_player.rs:319`, `:328`), also for a title change. The two selects build
  the same lists once more (`src/entities/select.rs:320`).
- `emit_kinds` starts with `Vec::new()` (`src/device/actor/state.rs:215`) and grows it.

The dirty state of the actor is three fields: `dirty_full: bool`, `dirty_part: u8`,
`dirty_labels: bool` (`src/device/actor/mod.rs:332-337`). The bits of `dirty_part` are
`PART_PLAYER` = 1, `PART_VOLUME_DB` = 2, `PART_VOLUME_ABSOLUTE` = 4, `PART_MUTE` = 8,
`PART_LEVELS` = 16 (`src/device/actor/state.rs:677-683`). A second `u8`, `first_emit`
(`src/device/actor/mod.rs:321`), holds `START_PENDING` = 1 and `HEOS_PENDING` = 2
(`src/device/actor/state.rs:52-54`). Both sets are used in `src/device/actor/heos_player.rs`
(`:10`, `:187`, `:201`, `:294`, `:319`) and `connect.rs` (`:8`, `:284`). Nothing stops a
`PART_*` bit in `first_emit`.

The Apple TV driver (commit `5a75f27`): `Dirty(u32)` in `src/device/state.rs:29`, with one
constant per group, `any`, `or`, `is_empty` and `|`. Each entity module has a `const fn` with
the groups of an entity (`src/entities/select.rs:54`). `entities::change(state, kind, dirty,
now)` returns `None` for an entity without a dirty group (`src/entities/mod.rs:163`). The actor
collects the groups and calls it for each entity (`src/device/actor/mod.rs:444`).

One difference stays: the Apple TV driver copies the device state into its own snapshot and
compares each field. This driver reads the state of the library, and the library names the
setting that changed. The groups here come from that name.

## Goals / Non-Goals

**Goals:**

- A change builds only the entities that show it.
- A change of a setting that no entity shows builds nothing.
- A title change does not build the source list or the sound mode list.
- The dirty set has a type. The two first-send flags cannot be mixed with it.
- The same form as the Apple TV driver: `Dirty`, group functions per entity module,
  `entities::change`.

**Non-Goals:**

- A change of what the Remote gets. The link, the position filter and the mark of the start
  (`start_pending`) stay.
- A fine split of the media values (play state, text, position, picture, repeat and shuffle) as
  in the Apple TV driver. Owner decision AC3418: the media player has the parts below. The code
  for the HEOS position and for the hold of the play state is not touched.
- A change of the library.

## Decisions

Owner decisions of 2026-12-22: AC3286 "big step", AC3291 inside it, AC3417 (a setting that no
entity shows builds nothing), AC3418 (media player parts), AC3419 (two `bool` fields).

1. **`Dirty(u32)` in the new file `src/device/state.rs`**, with the API of the Apple TV type:
   `NONE`, `ALL`, `any`, `or`, `is_empty`, `BitOr`, `BitOrAssign`. The groups:

   | Group | Marked by |
   | ----- | --------- |
   | `POWER` | only as part of `ALL`: connection, power of the main zone, configuration |
   | `VOLUME`, `MUTE` | `Setting::Volume`, `Setting::Muted` of the main zone |
   | `SOURCE` | `Setting::Source` of the main zone |
   | `SOURCES` | `Setting::Sources` |
   | `SOUND_MODE` | `Setting::SoundMode`, `Setting::SoundModeCategory` of the main zone |
   | `SOUND_MODES` | `Setting::SoundModes` |
   | `PLAYER` | `Setting::NowPlaying`, each HEOS change, the remembered pause |
   | `SIGNAL` | `Setting::Signal` |
   | `TUNER` | `Setting::Tuner` |
   | `DIMMER`, `ECO`, `SLEEP` | `Dimmer`, `EcoMode`, `Sleep` of the main zone |
   | `SOUND_SETTINGS` | `Setting::SoundSettings` |
   | `MULTI_EQ`, `DYNAMIC_EQ`, `REFERENCE_LEVEL`, `DYNAMIC_VOLUME` | the setting of the same name |
   | `DIRAC` | `Setting::DiracFilter`, `Setting::DiracSlot` |
   | `TONE` | `ToneControl`, `Bass`, `Treble` |
   | `TRIGGERS`, `BLUETOOTH`, `DIGITAL_CODEC` | the setting of the same name |
   | `PICTURE`, `VIDEO` | `PictureSettings`, `VideoSettings` |
   | `QUICK_SELECT` | `QuickSelect` of the main zone, `QuickSelectNames` |
   | `SPEAKER_PRESET`, `ALL_ZONE_STEREO`, `INSTA_PREVUE` | the setting of the same name |

   29 groups, 3 bits are free. A group is one value that the library reports, so the table from
   a setting to its group has one group per row. What an entity reads is listed on the entity
   side (decision 3).

   Alternative: a few wide groups (for example one for all sound settings). Rejected: it saves
   nothing, and a change would build entities that cannot have changed.

2. **`Dirty::of(setting: Setting, zone: Option<Zone>) -> Dirty`, a `const fn` of the type**, is the only place
   that knows the settings:

   - `Setting::Power` of the main zone gives `ALL`: every value is empty while the main zone is
     off.
   - A change of zone 2 or zone 3 gives `NONE`: the entities read only the main zone.
   - The other 33 shown settings give their group, as in the table.
   - The 33 settings that no entity shows are listed by name and give `NONE` (AC3417).
   - `Setting` is `#[non_exhaustive]`. The `_` arm gives `ALL`: a setting of a newer library
     builds all entities until it gets a row.

   These give `ALL` too: lost changes (`change` is `None`), a new connection status (also when
   the reads over HTTP start to fail or to work again), the first sends of a connection, and a
   configuration change that decides which entities the receiver has or what they show: a new
   configuration from the device manager, a stored probe, new receiver values, new missing
   sources (`config_changed`), new stored names (`save_names`).

3. **Each entity module names the groups of its entities**, as the Apple TV driver does:
   `groups(kind) -> Dirty` in `select.rs`, `sensor.rs`, `switch.rs` and `number.rs`. Examples:
   the sensor `SoundMode` reads the signal and the sound mode (`SIGNAL | SOUND_MODE`); the sensor
   and the select `InputSource` read the source and its names (`SOURCE | SOURCES`); the remote
   entity has only `POWER`. A select has a second function, `list_groups(kind)`, for its options.

4. **`entities::change(view, kind, dirty) -> Option<Change>` replaces `attributes`,
   `current_attributes` and `level_attributes` on the send path.** It returns `None` when no
   group of the entity is marked. Parts inside an entity:

   - Media player (AC3418): the volume and the mute for `VOLUME | MUTE`; the source list for
     `SOURCES`; the sound mode list for `SOUND_MODES`; all other attributes together for
     `PLAYER | SOURCE | SOURCES | SOUND_MODE | SOUND_MODES | TUNER`. `POWER` builds every part.
     The source name is the title of a source without a title, and the tuner text is the title
     of the tuner, so these groups are in the last part.
   - Select: the state and the current option for `groups(kind)`; the options only for
     `list_groups(kind) | POWER`. The options of most selects are fixed, so they go out only
     with `POWER`. This replaces `has_many_options` and the `labels` flag.
   - Sensor, switch, number, remote: all attributes. They are small.

   Alternative: give the dirty set to the link and build there. Rejected: the link has no
   receiver state, and the Apple TV driver builds in the actor too.

5. **The actor has one field `dirty: Dirty`** in place of `dirty_full`, `dirty_part` and
   `dirty_labels`. A change marks its groups and arms the 50 ms timer; `NONE` arms nothing.
   `flush_emit` takes the set and builds. While the first send waits for HEOS, the set stays;
   the first send builds `ALL` and clears it. `Vec::with_capacity` with the entity count for
   `ALL`, else with a small fixed number.

   The order rule of ADR 0028 holds on every send path: the build walks the entity kinds in
   the order of `EntityKind::all`, media player first, and leaves out the entities without a
   marked group. It checks the group first (`entities::shows`, which reads no configuration)
   and then whether the receiver has the entity (`EntityKind::has`): a volume step checks the
   configuration for 3 entities, not for all (AC3420). The fixed start size of 4 stays: most
   sends have 1 to 3 entities, and a send of the signal group (16 entities) grows the list
   twice (AC3421).
   The HEOS state is locked only while the last part of the media player is built, as today.
   The kept option of the sound mode (`sound_mode`) is read again for
   `SOUND_MODE | SOUND_MODES`, the picture address when the last part of the media player is
   built.

   A build without any entity sends no event. This happens when the receiver has none of the
   entities of the marked groups.

6. **Two `bool` fields replace `first_emit`** (AC3419): `start_wait` (was `START_PENDING`) and
   `heos_wait` (was `HEOS_PENDING`). The Apple TV driver has no such flags, so there is no form
   to follow. The method `start_pending` keeps its name and its rule.

7. **A value that is not available still beats a stale value** (ADR 0019). Every event after
   which the driver cannot know a value marks `ALL`: connection lost or made, main zone off or
   on, lost changes, unknown setting. A group send can only leave out an entity whose inputs
   did not change. The test of decision 8 checks this.

8. **Tests.**

   - Table test (the guard of AC3417): a fixed list of telnet lines, at least one per shown
     setting and one per kind of setting that is not shown, is applied in random order with
     `proptest`. After each line: (a) every entity outside the marked groups has the same
     attributes as before; (b) for every entity, the last known attributes plus the result of
     `entities::change` are equal to a full build. (b) also checks the parts of the media player
     and the options of the selects.
   - Every `SelectKind`, `SensorKind`, `SwitchKind` and `NumberKind` has at least one group.
   - Entity tests: a volume change gives only the volume and the mute; a title change gives the
     media player without lists; the options of a select go out only with their list group.
   - Actor test with the fake receiver: a dimmer change sends the dimmer select and the dimmer
     sensor only; a volume change sends the media player first, then its two sensors; a channel
     level change sends nothing.
   - The code is broken once per new test to see it fail.

9. **Allocation limits** (`src/entities/alloc_tests.rs`, ADR 0037). The tests build through
   `entities::change` into a list with the start size of the actor, as the actor does. The
   tests of today collect into a list that grows: this is most of the byte difference of the
   first row.

   | Test | Today | After |
   | ---- | ----- | ----- |
   | `alloc_update_path` (`ALL`, 71 entities) | ≤ 360, ≤ 31 400 B | 321, 17 963 B; limit ≤ 325, ≤ 18 900 B |
   | `alloc_volume_update` (3 entities) | ≤ 3, ≤ 540 B | 2, 512 B; limit as before |
   | `alloc_title_update` (new, `PLAYER`, 1 entity) | full build | 6, 537 B; limit ≤ 6, ≤ 565 B |
   | `alloc_setting_update` (new, `DIMMER`, 2 entities) | full build | 3, 264 B; limit ≤ 3, ≤ 280 B |
   | `alloc_signal_update` (new, `SIGNAL`, 16 entities) | full build | 19, 1 828 B; limit ≤ 20, ≤ 1 920 B |
   | `alloc_hidden_setting_update` (new, `NONE`) | full build | exactly 0 |

   The limits are the measured count and the measured bytes plus about 5 %. Measured on
   2026-12-22 on macOS (aarch64).

Bounds: none new. The 50 ms wait and the other time limits stay.

## Risks / Trade-offs

Failure Mode Analysis (the entities and messages the Remote gets):

- [An entity reads a value whose group it does not list] → it keeps an old value until the next
  send of `ALL`. The table test (decision 8) fails for such an entity for every line of its list.
- [A setting is listed as "no entity" but an entity shows it] → same effect, same test, part (a).
- [The library reports a value without a `Change`, or over HTTP only] → not new: today nothing
  is sent either without a `Change`. The values of a read over HTTP come as `Change` too.
- [The link has no known attributes for an entity after a change of the entities, or only a
  part of them (a select without its options), for example after two configuration changes
  close together] → the link asks the actor for all entities after each change of the entities
  (`DeviceMsg::SendAll`, AC3422, AC3423). It costs one build of all entities for each change
  of the entities, which is rare. Before, the next receiver event that built all entities gave
  the entity its state.
- [A newer library adds a setting] → `ALL`, as today. It costs a full build until it has a row.
- [A value changes together with another one that the receiver does not report]
  (`Setting::quiet_changes`) → the delayed read gives its own `Change` for each value. Not
  changed.
- [The options of a select change without a marked list group] → covered by part (b) of the
  table test for the lists that depend on the state (source, sound mode, Dirac, MultEQ, quick
  select). The lists from stored names change only with the configuration, which marks `ALL`.
- [The first send or the HEOS wait loses a group] → the first sends build `ALL`; the set is
  cleared only by a send.
- [The play state hold or the kept item sees fewer builds] → they are updated when the last part
  of the media player is built, which is every build that had the media player with all
  attributes before.
- [The list test does not have a line for a setting] → the list is checked against the table: a
  test fails when a shown group has no line.

Trade-off: two tables must be kept current (setting to group, entity to groups). The tests
above fail when one is not.

## Migration Plan

Nothing to migrate. Verification target: unit tests (the type, the table test, the groups of
every entity), actor tests with the fake receiver, the allocation tests, built with the default
features, without them and with `sensitive-logs`; then `tools/remote-sim` with a real receiver:
the steps that change the volume, the mute, the dimmer, the source and the sound mode, a
standby and wake-up, and HEOS playback with a title change. A real Remote test comes last and
only with the whole batch.

## Open Questions

None.
