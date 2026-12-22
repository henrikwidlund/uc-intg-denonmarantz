# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-22
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: media-player-press-and-hold

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the hold and the release come from the library; the driver adds no hold logic of its own.
- docs/adr/0016-answer-a-command-at-once.md - the handler answers a hold at once and queues it to the actor.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a refused hold gets the answer of its tap.
- docs/adr/0026-remote-runs-end-at-the-next-command.md - a release ends the runs; a media player hold uses the same end.
- docs/adr/0027-press-and-hold-is-off-by-default-with-a-measured-pace.md - the switch, the set of commands that repeat and the pace stay; the media player uses them.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md - the receiver check is in `tools/remote-sim`.
- docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - the `hold` check lowers the volume only and sets it back.

## Repository-Level ADRs Created

- docs/adr/0059-one-press-and-hold-switch-for-the-remote-entity-and-the-media-player.md

## Notes

ADR 0059 supersedes nothing: ADR 0027 stays in force as it is.
