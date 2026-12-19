# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-19
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: driver-core

## In-Force ADR Context Reviewed

- docs/adr/0001-adopt-openspec.md - the workflow this backfill follows.
- docs/adr/0011-setup-on-the-library-device-setup-flow.md - the setup writes the store that the device manager follows, and calls `merge` and `StartAgain`.
- docs/adr/0014-the-mac-address-is-the-device-key.md - the receiver id in `config.json` and the entity ids.
- docs/adr/0015-connect-only-receivers-that-a-remote-uses.md - the link of each receiver, which the device manager starts and restarts.
- docs/adr/0019-show-unavailable-not-stale-values.md - a restarted receiver shows unavailable until it connects.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - `ucr-integration` is pinned to a commit, so library behavior that this change takes as it is changes only with a bump.

## Repository-Level ADRs Created

- docs/adr/0002-a-rust-driver-that-takes-over-python-receivers.md - own driver id, reads the Python `config.json` and keeps entity ids and command names; entities, activities and macros are set up again.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the driver runs on `ucr-integration` and adds own code only where the library has no way.
- docs/adr/0004-one-device-actor-per-receiver-on-one-thread.md - one actor and one link per receiver, all tasks on one thread.
- docs/adr/0005-log-through-the-library-logger.md - the library logger and its log level page.
- docs/adr/0006-what-the-log-may-hold.md - receiver values yes, Remote text cut, backup never, full lines only with `sensitive-logs`.
- docs/adr/0007-unwind-and-restart-a-receiver-after-a-panic.md - unwind, restart one receiver at most 3 times in 10 minutes, abort on a manager panic.
- docs/adr/0008-config-json-stays-python-compatible-and-is-checked-on-load.md - Python-compatible file, only the id must be valid, other bad values fall back, unknown fields kept, learned texts cleaned, the newest 3 bad files kept.
- docs/adr/0009-merge-a-stored-receiver-per-value.md - setup and running driver values merged per value.
- docs/adr/0010-mdns-announcement-through-the-library.md - the library announces the driver; the receiver library searches receivers.
- docs/adr/0042-backups-from-before-ucr-integration-cannot-be-restored.md - a backup of version 0.0.9-pre10 or earlier is refused; the user makes a new one.

## Notes

Backfill on the adoption day: the decisions were made before OpenSpec was adopted and are recorded
as accepted on 2026-12-19. Where a reason was not written down when the decision was made, the ADR
says that the reason is reconstructed.
