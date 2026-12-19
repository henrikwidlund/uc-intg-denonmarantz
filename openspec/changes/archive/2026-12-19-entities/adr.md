# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-19
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: entities

## In-Force ADR Context Reviewed

- docs/adr/0001-adopt-openspec.md - the workflow this change follows.
- docs/adr/0002-a-rust-driver-that-takes-over-python-receivers.md - entity ids, names and simple command names stay the ones of the Python integration.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the entities are kinds of the library; the library builds the entity lists and states.
- docs/adr/0004-one-device-actor-per-receiver-on-one-thread.md - entity commands and remote runs run in the device actor.
- docs/adr/0013-probe-over-the-telnet-connection-of-the-driver.md - the probe result decides some entities and commands.
- docs/adr/0016-answer-a-command-at-once.md - every entity command is answered before it is sent; a remote run goes on after the answer.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - commands the receiver does not have, unknown options and toggles with an unknown state answer OK.
- docs/adr/0018-keep-known-values-while-the-start-answers.md - the attributes of each kind keep their known values during a start.
- docs/adr/0019-show-unavailable-not-stale-values.md - the entity states while the receiver is not connected.
- docs/adr/0021-heos-is-a-second-link-inside-the-device-actor.md - the HEOS features of the media player and the transport keys.
- docs/adr/0038-golden-files-pin-the-entity-definitions.md - the definitions of this change are pinned by golden files.

## Repository-Level ADRs Created

- docs/adr/0024-a-receiver-gets-only-what-it-has.md - entities, simple commands and UI page items only for the features a receiver has; nothing left out because of a missing feature list or version; one button mapping for all.
- docs/adr/0025-simple-commands-are-typed-library-calls.md - each simple command runs a typed call or toggle of `denon-marantz`; raw text only for user text.
- docs/adr/0026-remote-runs-end-at-the-next-command.md - remote runs run in the background and end at the next command that the driver takes, standby or a closed connection; `stop_send` is 501 without press-and-hold.
- docs/adr/0027-press-and-hold-is-off-by-default-with-a-measured-pace.md - press-and-hold behind `UC_PRESS_AND_HOLD`, only volume, cursor and level steps repeat, 100 ms or 200 ms per receiver step.
- docs/adr/0028-entities-go-out-media-player-first.md - kind order per receiver; library order for library answers.
- docs/adr/0045-a-repeated-sequence-repeats-as-a-whole.md - `[A, B]` twice is `A B A B`.

## Notes

Backfill: the decisions were made before the adoption of OpenSpec and are recorded on the
adoption day.
