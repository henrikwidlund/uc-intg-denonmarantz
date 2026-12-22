# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-22
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: emit-only-changed-groups

## In-Force ADR Context Reviewed

- docs/adr/0019-show-unavailable-not-stale-values.md - a value that is not known must not look known. A lost connection, a power change of the main zone and lost changes mark all groups, so every entity is built. Not changed.
- docs/adr/0018-keep-known-values-while-the-start-answers.md - the mark of a send during the start (`start_pending`) stays as it is; only the two bits become two `bool` fields. Not changed.
- docs/adr/0028-entities-go-out-media-player-first.md - the changes of one send stay in kind order: the entities are still walked with `EntityKind::all`, and the ones without a marked group are left out. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the new group sends get tests with limits, by the same rule (measured count, bytes plus about 5 %). Not changed.
- docs/adr/0020-the-media-position-is-a-pair-filtered-in-one-place.md - the position pair and its filter in the link are not touched: the position stays in the `PLAYER` group with the other media values. Not changed.
- docs/adr/0021-heos-is-a-second-link-inside-the-device-actor.md - HEOS changes mark the `PLAYER` group; the HEOS state is still locked only while the media player is built. Not changed.
- docs/adr/0004-one-device-actor-per-receiver-on-one-thread.md - the dirty set is a field of the actor; no lock and no new task. Not changed.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the library still gets only the changed attributes from the link. Not changed.

## Repository-Level ADRs Created

- docs/adr/0058-entities-are-built-from-dirty-groups.md - changes mark typed state groups, and a send builds only the entities and entity parts that show a marked group; a new entity or a new shown setting must be added to the two tables.

## Notes

The Apple TV driver has the same rule with its own groups. Its group list is not copied: the
groups follow what each device reports.
