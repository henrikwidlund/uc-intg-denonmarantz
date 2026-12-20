# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-20
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: reconnect-max-5s

## In-Force ADR Context Reviewed

- docs/adr/0043-the-reconnect-wait-comes-from-ucr-integration.md - the reconnect wait is the library default; superseded by ADR 0051.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the wait still comes from the library policy; only the longest wait is set.
- docs/adr/0015-connect-only-receivers-that-a-remote-uses.md - the tries run only while a Remote uses the receiver, so the shorter wait adds tries only then.
- docs/adr/0050-receiver-timing-comes-from-the-library-with-a-stable-telnet-time.md - the telnet waits of the receiver library; not changed.

## Repository-Level ADRs Created

- docs/adr/0051-the-reconnect-wait-comes-from-ucr-integration-at-most-5-s.md - ADR 0043 with a longest wait of 5 seconds, a constant of the driver.

## Notes

The 5 second value follows the Apple TV driver (commit `9d65523` there) and the Android TV driver.
