# Proposal

## Why

The Remote shows two buttons that do nothing. The media player of a receiver that may have HEOS
always lists the features `repeat` and `shuffle`. The two commands reach HEOS only while HEOS is
in use: HEOS plays in the main zone. At any other time, for example on a TV source, the command
is answered OK and sends nothing. The user presses the button, nothing happens, and the Remote
gives no reason.

The Remote takes a changed feature list of a media player without a new add of the entity (tested
by the maintainer with the Apple TV driver on a real Remote, firmware 2.15.0). The Apple TV
driver already lets its `shuffle` and `repeat` features follow the device (ADR 0035 of the Apple
TV driver). A compare of the two drivers found the difference (finding AC3794).

## What Changes

- The media player lists `repeat` and `shuffle` only while HEOS is in use. This is the test that
  the commands use, so the buttons are shown exactly while they work.
- The definition at the start of the driver, and of a receiver that is added, has neither
  feature. They are added when HEOS is in use.
- While the driver does not know whether HEOS is in use, the media player keeps the two features
  as they are: while the receiver is not connected (also in the standby of the Remote), while the
  power or the source of the main zone is not known, and on network audio while HEOS is not
  connected or has not answered. A feature changes only on a known value.
- A change gives the media player a new definition. The entity keeps its id, its name, its
  attributes and the subscriptions of the Remotes. A new name, other found values and a restart
  of the receiver after a panic keep the two features.
- The commands do not change. `repeat` and `shuffle` that come while HEOS is not in use, for
  example from an activity, are answered OK and send nothing, as today.
- `media_position` and `media_duration` do not change: a receiver that may have HEOS lists them
  from the start.
- The remote entity and the selects do not change.
- `tools/remote-sim`: the `heos` check also compares the two features with HEOS.

Integration API messages: the event `entity_available` with the new definition of the media
player (through `EntityHandle::redefine` of the integration library, the call that the driver
uses for a changed configuration today), and `get_available_entities`. Entity features: `repeat`
and `shuffle` of the media player. No new message.

Receiver commands: none new, and none at all for the feature check. The check reads the state
that the driver has already: the power and the source of the main zone from telnet or HTTP, and
the player state from HEOS. No query is added to a connect.

No change to `config.json`. No new dependency.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `media-player`: `repeat` and `shuffle` are listed only while HEOS is in use; they keep their
  value while the HEOS state is not known; a change keeps the entity; a `repeat` or `shuffle`
  command is answered OK also while the feature is not listed.
- `remote-simulator`: the `heos` check compares the `repeat` and `shuffle` features with HEOS.

## Impact

- Driver: `src/entities/media_player.rs` (the feature lists, `entity`, the new rule
  `lists_repeat_shuffle`), `src/device/actor/state.rs` (`send_groups`),
  `src/device/actor/mod.rs` (the value that the actor keeps), `src/device/mod.rs` (`EventSink`
  and the report to the device manager), `src/driver/manager.rs` (`Device`, `ActorStart`, the
  report) and `src/driver/entity_set.rs` (`add_entities`, `sync`, `redefine_kind`).
- `src/driver/link.rs`: only the three test calls of `sync`.
- Not changed: the command path (`src/device/commands.rs`,
  `heos_target`), the remote entity and the selects.
- Tests: `src/entities/output_tests.rs`, `src/entities/alloc_tests.rs`, the three golden files in
  `src/entities/golden/`, `src/device/actor/heos_player_tests.rs`, `src/device/actor/tests.rs`,
  `src/driver/manager/tests.rs`, `src/driver/entity_set.rs`, `src/driver/handlers/tests.rs`,
  `src/device/mod.rs`.
- Test tool: `tools/remote-sim/src/checks.rs` (`heos`) and `tools/remote-sim/README.md`.
- Docs: `README.md`, `docs/ARCHITECTURE.md`, `CHANGELOG.md`, and the new ADR 0074 with its line
  in `docs/adr/README.md` (see adr.md).
- Users: the repeat and shuffle buttons of the media player are shown only while HEOS plays in
  the main zone. An open media player screen shows the change after it is opened again (a fault
  of the Remote UI). An activity or a page that uses one of the two buttons shows no control for
  it while HEOS is not in use.
