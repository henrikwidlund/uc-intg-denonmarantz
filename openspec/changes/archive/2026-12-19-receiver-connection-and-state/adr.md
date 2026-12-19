# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-19
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: receiver-connection-and-state

## In-Force ADR Context Reviewed

- docs/adr/0001-adopt-openspec.md - the workflow this backfill follows.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the library tells the driver which receivers a Remote uses and keeps the entity states.
- docs/adr/0004-one-device-actor-per-receiver-on-one-thread.md - the device actor owns the connection, the reads and the commands of a receiver.
- docs/adr/0006-what-the-log-may-hold.md - the log lines of commands that are not done, and the telnet and HEOS lines.
- docs/adr/0007-unwind-and-restart-a-receiver-after-a-panic.md - a command for a stopped device actor answers 503.
- docs/adr/0008-config-json-stays-python-compatible-and-is-checked-on-load.md - the values that the connection stores in `config.json`.
- docs/adr/0013-probe-over-the-telnet-connection-of-the-driver.md - the stored probe decides which queries the reads leave out.
- docs/adr/0024-a-receiver-gets-only-what-it-has.md - the entity set that the state sends and the known values follow.
- docs/adr/0026-remote-runs-end-at-the-next-command.md - remote runs end at a new command, a disconnect and a close.
- docs/adr/0027-press-and-hold-is-off-by-default-with-a-measured-pace.md - a hold is a command of one step with its own repeat.
- docs/adr/0028-entities-go-out-media-player-first.md - the order of the entities in a send.

## Repository-Level ADRs Created

- docs/adr/0015-connect-only-receivers-that-a-remote-uses.md - a receiver is connected while a Remote uses it; a command connects it; no idle timer.
- docs/adr/0016-answer-a-command-at-once.md - a handler parses, queues and answers at once; a single command has 9 seconds.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a command that the user can send again answers OK, and the log says why.
- docs/adr/0018-keep-known-values-while-the-start-answers.md - known values stay while the start of a connection answers, at most 30 seconds.
- docs/adr/0019-show-unavailable-not-stale-values.md - a failed connect or a receiver that answers on no link shows unavailable; a disconnect at standby and a connect again at once keep the values.
- docs/adr/0020-the-media-position-is-a-pair-filtered-in-one-place.md - the actor sends the position of now with its time; one pre-filter in the link compares pairs.
- docs/adr/0021-heos-is-a-second-link-inside-the-device-actor.md - HEOS is a second connection of the device actor; transport to HEOS, volume on the receiver.
- docs/adr/0022-receiver-timing-comes-from-the-library.md - the driver uses the library defaults for receiver timing.
- docs/adr/0023-restart-a-slow-connect.md - a start or identify slower than 3 times the fastest of the last 5 starts is started again.
- docs/adr/0043-the-reconnect-wait-comes-from-ucr-integration.md - the wait between connect tries is the `RetryPolicy` default of `ucr-integration`.
- docs/adr/0044-single-typed-queries-only-for-values-the-receiver-may-have.md - the driver asks single typed queries, only for values that the receiver may have.

## Notes

Backfill: the ADRs record decisions that the code at commit `c1cbe4b` already follows. Older
approaches are listed under "Alternatives considered" of the ADR in force. Where a reason was not
written down when the decision was made, the ADR says that it is reconstructed.
