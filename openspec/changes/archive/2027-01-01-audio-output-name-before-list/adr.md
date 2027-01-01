# ADR Review Manifest

## ADR Review Completed

- Date: 2027-01-01
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: audio-output-name-before-list

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the table of known mode names and the select code of `Dolby Atmos` are in the library (`SoundModeList::name_for`, `SoundModeGroup::from_list_name`). Followed. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the sensor runs for each receiver event. Followed: `name_for` does not allocate (allocation test of the library), and the sensor text is built as before. Not changed.
- docs/adr/0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md - a new rev needs a read of the library diff for the speaker setting rules. Followed: the range `808f467..2766165` changes only the sound mode list code, its tests, fuzz target, docs and OpenSpec files. Not changed.
- docs/adr/0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md - the same read for the main zone rules. Followed: no such change. Not changed.

No ADR names the text of the Audio Output sensor, so no ADR is superseded.

## Repository-Level ADRs Created

None. The decision is narrow and lives in `design.md`.
