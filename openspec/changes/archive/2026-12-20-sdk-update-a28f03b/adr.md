# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-20
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: sdk-update-a28f03b

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the driver runs on `ucr-integration`; the pin moves, the rule stays.
- docs/adr/0005-log-through-the-library-logger.md - the log comes from the library logger; its `mdns_sd` level changes with the pin (#185).
- docs/adr/0011-setup-on-the-library-device-setup-flow.md - the standard setup flow now waits for the manager to apply the list (#183); the decision stays.
- docs/adr/0015-connect-only-receivers-that-a-remote-uses.md - a command that ends a standby wakes the receiver; with the library wait off the actor waits for that connect.
- docs/adr/0016-answer-a-command-at-once.md - the handler answers at once and the actor waits for the connect; the library wait is turned off to keep this.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the library stays pinned to a git revision.
- docs/adr/0036-test-waits-use-one-shared-limit.md - the wait-limit check names the new `TestRemote` calls.
- docs/adr/0043-the-reconnect-wait-comes-from-ucr-integration.md - the default `RetryPolicy` does not change; not changed.

## Repository-Level ADRs Created

None.

## Notes

Turning the library wait off follows from ADR 0016 and lives in design.md.
