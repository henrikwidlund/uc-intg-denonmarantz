# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-24
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: dirac-filter-mark-gaps

## In-Force ADR Context Reviewed

- docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md - the list of the speaker settings and the rule that they are not sent while the filter is active or not known. Followed. Not changed.
- docs/adr/0062-when-the-selected-dirac-live-filter-counts-as-not-known.md - the points that set the filter mark. Point 2 says that the first speaker preset report of a connection does not count; point 7 names only the source select of the media player; one sentence says that `action_marks_filter` decides for the media player and the remote entity. This change makes the first report count after the start, adds the source select of the select entity, and lets the select entity decide in `select_option`. These three places are superseded by ADR 0066; the rest is not changed.
- docs/adr/0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md - the library decides which text selects a speaker preset or a filter slot. The select entity sends typed commands and asks no text rule. Not changed.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a refused speaker command and an option that is not valid are answered OK. Not changed.
- docs/adr/0065-a-command-that-is-not-possible-carries-a-typed-reason.md - the reason `FilterNotKnown` of a command that is held back. Used as it is. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the allocation tests guard the code that runs for each receiver event. The change adds one read of a flag in `changed` and no allocation. Not changed.
- docs/adr/0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md - the start waits for no query that a receiver may never answer, and a new entity must not make the start slower. Followed: no query and no wait is added. Not changed.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md and docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - the receiver check is a sim run that follows the volume and Dirac Live rules. Not changed.

## Repository-Level ADRs Created

- docs/adr/0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md - a point of ADR
  0062 that names a command holds for every entity that can send it, and an exception for the
  start holds only while the start runs: the first speaker preset report sets the mark after
  the start; the source select of the select entity sets it after the start; every command sets
  the mark through one value that tells the actor when the send has ended; the select entity sets
  the mark only for an option that is in its list. It supersedes the first report sentence of point 2, the source
  select words of point 7 and the "One function decides" sentence of ADR 0062.

## Notes

None.
