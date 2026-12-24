# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-24
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: library-main-zone-rules

## In-Force ADR Context Reviewed

- docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md - the list of the speaker settings and the query form "its name, at most one digit and `?`". The library has a stricter query form at the new pin. New ADR 0070 supersedes the query form; the rest is not changed.
- docs/adr/0062-when-the-selected-dirac-live-filter-counts-as-not-known.md - point 7: a command of the driver that can turn the main zone on sets the mark after the start, also when the zone is on; text that starts with `PWON` or `ZMON` counts. Followed: the library rule finds the same texts. Its `Related` names the driver function `turns_main_on`, which is removed. New ADR 0070 supersedes this name; the rest is not changed.
- docs/adr/0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md - the library owns the speaker rules; the driver keeps `turns_main_on` because the library has no such rule; the library diff is read at each bump of the pin. The diff `7371607..47e9485` was read. New ADR 0070 supersedes the `turns_main_on` sentence; the rest is not changed.
- docs/adr/0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md - a point that names a command holds for every entity that can send it; a source select counts for the media player and the select entity; the source select of the remote entity is a cost. New ADR 0070 supersedes the list of the entities and this cost; the rest is not changed.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the libraries are git dependencies with a `rev`; both lock files move together. Followed. Not changed.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - a rule that belongs in a library is not built in the driver. Followed: the driver rule is removed. Not changed.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a refused speaker command is answered OK. Not changed.
- docs/adr/0065-a-command-that-is-not-possible-carries-a-typed-reason.md - the reasons `FilterActive` and `FilterNotKnown`. Used as they are. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the two library functions do not allocate, and `action_marks_filter` runs for a command, not for a receiver event. Not changed.
- docs/adr/0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md - the start must not get slower. Followed: no query and no wait is added at the start; a source select during the start sets no mark. Not changed.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md and docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - the receiver check is a sim run that follows the volume and Dirac Live rules. The sim asks the same library rule. Not changed.

## Repository-Level ADRs Created

- docs/adr/0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md - the
  library owns the rule for text that turns the main zone on or selects its source, and the
  query form of a speaker setting; a source select counts for every entity that can send it. It
  supersedes the query form of ADR 0061, `turns_main_on` in `Related` of ADR 0062, the
  `turns_main_on` sentence of ADR 0064, and the list of the entities in point 2 and the remote
  entity cost of ADR 0066.

## Notes

None.
