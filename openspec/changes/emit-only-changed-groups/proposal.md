# Proposal

## Why

A receiver sends many events. For most of them the driver builds the attributes of all entities
(71 on a full receiver), and the link then drops the values that did not change. A title change
builds the source list and the sound mode list again. This work runs on the Remote, which has a
small CPU. The Apple TV driver builds only the entities of the state groups that changed
(`Dirty`). The maintainer wants both drivers to do it the same way (findings AC3286 and AC3291 of
the cross-repo compare 12).

The device actor also keeps two sets of `u8` bits with overlapping numbers and no types
(`START_PENDING`, `HEOS_PENDING` and `PART_*`). A wrong mix compiles.

## What Changes

- A typed set of state groups, `Dirty`, as in the Apple TV driver. Each change of the receiver
  or of the HEOS player marks its groups.
- A send builds only the entities that show a marked group. The media player and the selects
  build only the parts that a marked group can change: a title change does not build the source
  list or the sound mode list.
- A setting that no entity shows builds nothing.
- `Dirty` replaces the `PART_*` bits and the flags `dirty_full`, `dirty_part` and
  `dirty_labels`. Two `bool` fields replace the `START_PENDING` and `HEOS_PENDING` bits.
- New allocation limits for the group sends.
- A configuration change of the actor that can change the entities (a stored probe, new receiver
  values, new missing sources) sends all entities at once. Before, the next receiver event that
  built all entities did this. For the same reason the link asks the actor for all entities
  after each change of the entities.

The values that the Remote gets do not change: the link already sends only the attributes that
differ from the last sent value.

Integration API messages: `entity_change` only, with the same content as today. Receiver
commands: none. `config.json`: not changed. New dependencies: none.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `test-conventions`: the scenario of the allocation tests has the new limit of
  `alloc_update_path`, and a scenario for a setting that no entity shows.

`entity-state` does not change: it already says that the driver sends "the attributes that the
changes can touch".

## Impact

- `src/device/state.rs` (new): `Dirty` and the table from a library setting to its groups.
- `src/entities/mod.rs`, `media_player.rs`, `select.rs`, `sensor.rs`, `switch.rs`, `number.rs`:
  the groups of each entity and `entities::change`.
- `src/device/actor/state.rs`, `heos_player.rs`, `connect.rs`, `config.rs`, `probe.rs`, `mod.rs`:
  the dirty set, the two wait flags and the send of all entities after a configuration change.
- `src/driver/link.rs`, `src/device/mod.rs`: the link asks the actor for all entities after each
  change of the entities (`DeviceMsg::SendAll`).
- `docs/ARCHITECTURE.md`, `docs/adr/README.md`.
- `src/entities/alloc_tests.rs` and the actor tests.
- `docs/adr/0058-entities-are-built-from-dirty-groups.md` (new).
- No user notices the change: no `CHANGELOG.md` entry.
