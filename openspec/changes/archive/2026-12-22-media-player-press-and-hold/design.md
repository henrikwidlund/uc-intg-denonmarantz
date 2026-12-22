# Design

## Context

Current State Analysis, measured at commit `0dbdd61` (`main`, `ucr-integration` pin `a71ff9a`,
`uc_api` tag `v0.27.0`):

- `configuration::read_press_and_hold` reads `UC_PRESS_AND_HOLD` once (`src/main.rs:51`). The
  manager passes the flag to `add_entities` and `sync` (`src/driver/entity_set.rs`), which give
  it to `remote::entity` and `RemoteHandler` only. `media_player::entity(cfg)` takes no flag.
- `RemoteHandler` sends `EntityCommand::PressAndHold` with the flag on
  (`src/driver/handlers.rs`). `EntityCommand::parse` maps it with `remote::parse_held`: a hold
  is `DeviceOp::Run` of a `RemoteRun` with a `hold_pace`, a release and a stop are
  `DeviceOp::EndRuns` (`src/entities/command/mod.rs`).
- `remote::hold_pace` picks the pace from the action, not from the entity: volume up and down
  and level steps 100 ms, cursor keys 200 ms, every other action `None`
  (`src/entities/remote.rs`).
- `media_player::parse` maps a media player command to an action. `Hold` and `Release` of the
  library fall into `_ => None`: `Blocked`, answered OK.
- The device actor runs a `RemoteRun` and ends runs at `EndRuns`. It takes a release without a
  kept hold: the remote entity already sends one after a refused hold (`press-and-hold`
  "A refused hold still ends the earlier hold").

Library facts at `a71ff9a` (`crates/ucr-integration/src/entity/media_player.rs`,
`engine/core.rs`):

- `Entity<MediaPlayer>::with_press_and_hold()` adds the feature at the end of the feature
  list; `with_features` replaces the list.
- With the feature, the handler gets one `MediaPlayerCommand::Hold { command, .. }` per hold and
  one `Release { command, reason, .. }` after it, also after a hold that the handler refused.
  Both are `#[non_exhaustive]`.
- The library holds only a simple command or a command without parameters, not `on`, `off` or
  `toggle`, and only when `press: true` is the only parameter. Every other request is a normal
  command.
- A media player `stop_send` that matches no hold is answered OK by the library. Without the
  feature the library answers it with 501.
- A hold owns the lane of its device: a hold of one entity ends the hold of the other entity
  of the same receiver, release first.

## Goals / Non-Goals

**Goals:**

- A held media player button behaves as the same button on the remote entity.
- One hold path in the driver for both entities.

**Non-Goals:**

- Turning `UC_PRESS_AND_HOLD` on by default. It needs a test with a real Remote first.
- New pace values or a new receiver measurement.
- A change to the device actor.

## Decisions

1. **One switch for both entities.** `UC_PRESS_AND_HOLD` gives the feature to the remote entity
   and the media player. Recorded in ADR 0059.
   - Alternative: a switch of its own for the media player. Rejected: two settings for one
     behavior, and the Apple TV driver uses one.
2. **The media player uses the pace rule of the remote entity (`hold_pace`).** Volume up and
   down, the cursor keys and the level steps repeat; every other command runs once at the hold.
   - Alternative: only the volume repeats. Rejected by the owner.
3. **`media_player::parse_held` maps a hold with the normal parse of the held command.** The
   hold has the name, the action and the refusal of its tap. A refused hold sends nothing to
   the actor; its release is still sent. Another command is given back and parsed as before.
4. **`EntityCommand` gets one variant for a media player command of an entity with
   press-and-hold**, as `PressAndHold` is for the remote entity. `MediaPlayerHandler` picks the
   variant from its flag. The parse builds the same `DeviceOp` values, so the actor does not
   change.
5. **A held command that runs once can run twice with older Remote firmware**, which sends a
   tap before the hold (remote-ui#127). The README says so; the switch stays off by default.
   - Alternative: send nothing at the hold of a command that does not repeat. Rejected: with
     newer firmware a held `play_pause` would do nothing.
6. **The `hold` check of `tools/remote-sim` runs for the remote entity and then for the media
   player**, with the same volume rules: the volume only goes down and is set back. Each part
   reads its start volume from the receiver, so that a volume that someone else lowered after
   the first part is not raised by the second.

## Risks / Trade-offs

Failure Mode Analysis (receiver commands that change the volume, what the Remote gets):

- [A held volume button on the media player] → the repeat of the remote entity path: 100 ms
  per receiver step, only after the send before it ended, ends at the release, after 300 ms
  without a request, at a new command, at standby and at a lost connection. No new way to
  raise the volume.
- [A hold of the media player while a button of the remote entity is held] → the library
  releases the first hold before it passes on the second; the actor ends the first repeat.
- [A refused hold] → answered as its tap; nothing is sent; its release ends the runs, as any
  release does.
- [A Remote that does not send holds for media player buttons] → the buttons work as taps, as
  with the switch off.
- [Older Remote firmware with the switch on] → a tap comes before the hold: one extra step, or
  a second run of a command that runs once.

## Migration Plan

No stored data changes. Verification target: unit tests of `parse_held`, end-to-end tests with
the test Remote of the library with the flag on and off, default features;
`tools/remote-sim` with a real receiver and `UC_PRESS_AND_HOLD=1`: the `hold` check for both
entities.

## Open Questions

None.
