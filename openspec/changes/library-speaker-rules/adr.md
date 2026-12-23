# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-23
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: library-speaker-rules

## In-Force ADR Context Reviewed

- docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md - the list of the speaker settings, the query form and "one function decides". The library function has the same list and the same query form; the one function is now the one of the library. The place of the rule (`changes_speakers`) is superseded by ADR 0064; the rest is not changed.
- docs/adr/0062-when-the-selected-dirac-live-filter-counts-as-not-known.md - point 1 (text that starts with `SPPR` and is not a query) and point 3 (text that starts with `PSDIRAC`, without `PSDIRAC OFF` and the query). The slot rule is the same. For the preset, only `SPPR ?` is a query now; the sentence of point 1 still fits. The place of the rule (`selects_filter_slot` in `Related`) is superseded by ADR 0064; the rest is not changed.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the library is pinned to an exact commit in both manifests; the driver and the test tool use the same one. Followed: both move to `7371607`. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the allocation tests guard the hot paths. The change removes one `String` from the toggle path and adds no allocation. Not changed.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a refused speaker command is answered OK. Not changed.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md - the receiver check is a sim run. Not changed.
- docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - the sim guard for speaker commands under a Dirac Live filter. It asks the library rule now; the list is the same. Not changed.

## Repository-Level ADRs Created

- docs/adr/0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md - the
  receiver library owns the rule that says which command changes a speaker setting, selects a
  speaker preset or selects a Dirac Live filter slot; the driver keeps the split of the table
  texts and `turns_main_on`; only `SPPR ?` is a query of the speaker preset; the library diff is
  read at each bump of the pin, and a driver test pins edge cases of text of the user. It
  supersedes the place of the rule in ADR 0061 (`changes_speakers`) and in ADR 0062
  (`selects_filter_slot`).

## Notes

None.
