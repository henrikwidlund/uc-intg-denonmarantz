# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-25
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: audio-output-list-name

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the lookup with the same words is in the library (`SoundModeList::entry_named`). Followed. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the sensor runs for each receiver event. Followed: the lookup does not allocate, and the sensor text is built as before. Not changed.
- docs/adr/0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md - a new rev needs a read of the library diff for the speaker setting rules. Followed: the range has no such change. Not changed.
- docs/adr/0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md - the same read for the main zone rules. Followed: no such change. Not changed.

No ADR names the text of the Audio Output sensor, so no ADR is superseded.

## Repository-Level ADRs Created

None. The decision is narrow and lives in `design.md`.
