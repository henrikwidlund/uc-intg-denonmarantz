# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-20
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: telnet-reconnect-wait

## In-Force ADR Context Reviewed

- docs/adr/0022-receiver-timing-comes-from-the-library.md - lists the library timing settings that the driver sets; superseded by ADR 0050.
- docs/adr/0043-the-reconnect-wait-comes-from-ucr-integration.md - the reconnect wait of the whole receiver; not changed.
- docs/adr/0015-connect-only-receivers-that-a-remote-uses.md - the driver drops the receiver at standby; the wake call matters only when it stayed connected.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the library stays pinned to a git revision.

## Repository-Level ADRs Created

- docs/adr/0050-receiver-timing-comes-from-the-library-with-a-stable-telnet-time.md - ADR 0022 with `stable_after` added to the settings that the driver sets.

## Notes

The wake decision is narrower than an ADR and lives in design.md.
