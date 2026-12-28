# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-28
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: waiting-runs-survive-a-connect-retry

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the driver solves each point as the Apple TV driver did, unless that fits a receiver badly. Followed: the close kind for a failed connect that is retried at once is the one of the Apple TV driver (`CloseKind::ConnectRetry`, ADR 0072). Not changed.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - the answers of the commands. Not changed: a run is answered OK when it starts to wait, as before.
- docs/adr/0026-remote-runs-end-at-the-next-command.md - a closed connection ends a remote run. Followed: at the close of a failed connect no connection existed, and the kept run has sent no step (ADR 0072). Each other close ends the runs. Not changed.
- docs/adr/0027-press-and-hold-is-off-by-default-with-a-measured-pace.md and docs/adr/0059-one-press-and-hold-switch-for-the-remote-entity-and-the-media-player.md - which commands repeat, the pace, and one hold path for both entities. Followed: the kept hold is in that one path. Not changed.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md - behavior that needs a receiver is checked in `tools/remote-sim` first. The sim cannot make a receiver fail one connect and accept the next, so the actor tests against the fake receiver are the evidence (design.md, Migration Plan). Not changed.
- docs/adr/0036-test-waits-use-one-shared-limit.md - the new tests wait with `WAIT_LIMIT` through the shared helpers; the fixed waits are times for an event that must not come. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - nothing is added to code that runs for each receiver event. A hold copies one `watch` receiver for each command, which does not allocate. Not changed.
- docs/adr/0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md - a case found by reading the code waits for device evidence, except a small safe fix. The case is a timing case of the driver, not a receiver quirk, and the fix sends only a run or a hold that came less than 9 seconds before its first send; the repeats of the hold go on until the release. Not changed.
- docs/adr/0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md - at a `StandbyEnded` the actor ends what sends and keeps what waits, with a second stop channel. Followed and not changed: this change uses the same rule and the same channel (`stop_sends`) for one more event, the close of a failed connect that is retried at once (ADR 0072).

## Repository-Level ADRs Created

- docs/adr/0072-the-close-of-a-failed-connect-that-is-retried-at-once-keeps-what-waits.md - the
  close of a failed connect that is retried at once ends what sends and keeps what has sent
  nothing and still waits: a remote run that waits for the connect, and a hold whose first send
  still waits. Every other close ends all runs and holds; a new place that closes uses
  `CloseKind::Plain`; `ConnectRetry` is only for a failed connect that is retried at once.

## Notes

None.
