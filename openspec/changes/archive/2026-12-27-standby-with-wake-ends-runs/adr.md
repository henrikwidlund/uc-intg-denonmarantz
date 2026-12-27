# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-25
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: standby-with-wake-ends-runs

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the driver uses the library first and solves each point as the Apple TV driver did, unless that fits a receiver badly. Followed: the link uses `Wanted::released` of the library, and the message `StandbyEnded` is the one of the Apple TV driver, with its rule for a hold that waits (ADR 0071). Not changed.
- docs/adr/0015-connect-only-receivers-that-a-remote-uses.md - the link sends `Connect` when a Remote starts to use the receiver and `Disconnect` when no Remote uses it anymore, and `Disconnect` only after it sent `Connect`. Followed: at a standby found with its end, a Remote uses the receiver, so nothing closes; a release from before the `Connect` of the link disconnects nothing. Not changed.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - the answers of the commands. Not changed: the answer of a hold does not depend on its repeat.
- docs/adr/0027-press-and-hold-is-off-by-default-with-a-measured-pace.md and docs/adr/0059-one-press-and-hold-switch-for-the-remote-entity-and-the-media-player.md - which commands repeat, the pace, and one hold path for both entities. Followed: the new end of a repeat is in that one path. Not changed.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md and docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - the receiver check is a sim run that follows the volume rules. The step `suspended_wake` follows them. Not changed.
- docs/adr/0036-test-waits-use-one-shared-limit.md - the new tests wait with `WAIT_LIMIT` through the shared helpers; the fixed waits are times for an event that must not come. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the command path keeps its allocation tests. The change adds one `watch` channel for each actor and one subscribe for each remote run; a hold subscribes to the new channel too, when its repeat starts. Not changed.
- docs/adr/0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md - a case found by reading the code waits for device evidence, except a small safe fix. The sim step `suspended_wake` of the Apple TV driver showed on 2026-12-25, against a real Apple TV, that a suspended driver finds the standby and its end together; both drivers have the same link loop and the same library revision. The fix cannot raise the volume or send more than before. Not changed.

## Repository-Level ADRs Created

- docs/adr/0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md - a
  standby that ended before the link saw it ends the remote runs that send and the repeat of a
  held button, keeps the commands and runs that wait, closes nothing and counts as no
  disconnect; a hold that waits keeps its repeat until its release.

## Notes

None.
