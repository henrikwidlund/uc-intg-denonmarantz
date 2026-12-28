# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-28
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: the-wake-up-command-follows-the-standby-end

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the driver uses the library first. Followed: the gate is one more `Wanted` of the library, and the library is not changed. Not changed.
- docs/adr/0004-one-device-actor-per-receiver-on-one-thread.md - all tasks run on one thread. Followed: the lock of the gate is never held by another task at the same time; it is there because a command handler must be `Send + Sync`. Not changed.
- docs/adr/0007-unwind-and-restart-a-receiver-after-a-panic.md - a restart makes a new actor and link and keeps the entities. Followed: the start of the new link forgets the releases of the gate, and a poisoned lock is used as it is. Not changed.
- docs/adr/0015-connect-only-receivers-that-a-remote-uses.md - the link connects and disconnects with the use of the receiver. Not changed: the link decides on `Connect` and `Disconnect` from its own counts.
- docs/adr/0016-answer-a-command-at-once.md - a handler answers at once. Followed: the gate adds no wait. Not changed.
- docs/adr/0026-remote-runs-end-at-the-next-command.md and docs/adr/0027-press-and-hold-is-off-by-default-with-a-measured-pace.md - what ends a run and a hold. Not changed: the actor is not touched.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md - behavior that needs a receiver is checked in `tools/remote-sim` first. Followed: the step `suspended_wake` has the case; its run is a task of this change. Not changed.
- docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - device tests protect the receiver and the room. Followed by the device task 4.1: the step changes only the dimmer and sets it back. Not changed.
- docs/adr/0036-test-waits-use-one-shared-limit.md - the new tests wait with `WAIT_LIMIT` through the shared helpers; the fixed waits are times for a message that must not come. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - nothing is added to code that runs for each receiver event. The look of a command at the gate allocates nothing (test `alloc_look_without_a_release`). Not changed.
- docs/adr/0059-one-press-and-hold-switch-for-the-remote-entity-and-the-media-player.md - one switch turns press-and-hold on for the remote entity and the media player. Followed: the hold of the media player goes through the same handler path and the same gate. Not changed.
- docs/adr/0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md - a standby with its end sends `StandbyEnded`, which ends what sends and keeps what waits. Followed, except one cost: "A run that woke the Remote and whose steps started before the actor got `StandbyEnded` ends after the steps it has sent." ADR 0073 supersedes that sentence only. The file is not changed.
- docs/adr/0072-the-close-of-a-failed-connect-that-is-retried-at-once-keeps-what-waits.md - the same rule for a failed connect. Not changed.

## Repository-Level ADRs Created

- docs/adr/0073-the-command-that-finds-the-end-of-a-standby-first-sends-standbyended-before-itself.md -
  the link and the command handlers of a receiver share a release gate. The first that finds a
  release with the receiver wanted sends `StandbyEnded`, a handler before its command. A
  handler takes no release while the receiver is not wanted. The link forgets the releases of
  the gate at `Disconnect`, and at a wake while it has no open `Connect`, which is also its
  start. It supersedes one cost of ADR 0071.

## Notes

The index line of ADR 0071 in `docs/adr/README.md` names the superseded sentence, as the lines
of the other ADRs with a partial supersede do.
