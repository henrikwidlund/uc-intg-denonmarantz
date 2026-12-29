# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-29
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: sdk-update-2bc9404

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the hold timeout and the log levels of the WebSocket crates come from the library; the driver adds no code for them. Not changed.
- docs/adr/0005-log-through-the-library-logger.md - the driver keeps the logger of the library; the cap of the WebSocket crates comes with it. Not changed.
- docs/adr/0006-what-the-log-may-hold.md - a trace log has no setup values or backup data from the WebSocket crates, unless `RUST_LOG` names them. Not changed.
- docs/adr/0027-press-and-hold-is-off-by-default-with-a-measured-pace.md - the switch and the measured pace stay. The timeout that ends a hold whose release got lost is not part of this ADR. Not changed.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the library stays pinned to a git revision, `uc_api` to a tag. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the range changes no path that runs for each receiver event; the allocation tests run with the new pin. Not changed.
- docs/adr/0059-one-press-and-hold-switch-for-the-remote-entity-and-the-media-player.md - the remote entity and the media player get the same hold timeout from the library. Not changed.

## Repository-Level ADRs Created

None. The value of the hold timeout is a decision of this change (design.md, Decision 1).

## Notes

None.
