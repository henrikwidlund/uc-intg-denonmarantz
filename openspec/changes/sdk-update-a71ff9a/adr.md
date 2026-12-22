# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-22
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: sdk-update-a71ff9a

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the driver runs on `ucr-integration`; the pin moves, the rule stays.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a command that is not supported keeps its error answer (501); the `stop_send` for the media player is such a command.
- docs/adr/0026-remote-runs-end-at-the-next-command.md - names the feature `stop_send`, its name at that time; the decision does not depend on the name and stays.
- docs/adr/0027-press-and-hold-is-off-by-default-with-a-measured-pace.md - names the feature `stop_send`, its name at that time; the switch stays off by default.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the library stays pinned to a git revision, `uc_api` to a tag.

## Repository-Level ADRs Created

None.

## Notes

The new feature name comes from the library and changes no decision.
