# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-23
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: typed-block-reason

## In-Force ADR Context Reviewed

- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a blocked command is answered OK and the log says why; `ServiceError::answers_ok` decides. Followed: `answers_ok`, `is_refusal` and the handlers are not changed. Not changed.
- docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md - the refused command is answered OK and logged at info level. Followed: the two filter reasons are the two variants that `BlockReason::level` puts at info. The ADR names no function for the level. Not changed.
- docs/adr/0062-when-the-selected-dirac-live-filter-counts-as-not-known.md - a refused command is logged at info level. Followed, as for ADR 0061. Not changed.
- docs/adr/0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md - which command is checked. Not touched: only the type of the answer of the check changes. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - tests with an exact count for paths whose count is small and fixed. Followed: two tests with the count 0 in `src/entities/alloc_tests.rs`. The two paths run once for each button press, not for each receiver event. Not changed.
- docs/adr/0006-what-the-log-may-hold.md - text of the Remote in a log line is cut and stays on one line. Followed: the reason is written through `RemoteError` at every place, as before. Not changed.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the command handlers and `CommandError` of the library. Followed: the mapping to `CommandError::Conflict` keeps its text. Not changed.
- docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - no receiver command changes, so no new device test rule. Not changed.

No ADR names `blocked_level`, `is_reason` or the compare of the reason text, so no ADR is
superseded.

## Repository-Level ADRs Created

- docs/adr/0065-a-command-that-is-not-possible-carries-a-typed-reason.md - a command that is not
  possible carries a typed reason (`BlockReason`); the level of its log line comes from the type;
  the text is built when it is written; a new reason is a new variant or one of the two text
  variants, never a text compare; the type is the payload of the error and not a wrapper of the
  parse result as in the Apple TV driver, because most reasons come from the device actor.

## Notes

The open change `more-switches-and-numbers` names `command::blocked_level` in its `design.md`
and `tasks.md` (task 9.4). That function is replaced by `BlockReason::level`. The files of that
change are not edited here.
