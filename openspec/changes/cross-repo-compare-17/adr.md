# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-29
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: cross-repo-compare-17

## In-Force ADR Context Reviewed

- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a command that is not done is answered OK when an error does not help the user, and a bad request (400) stays an error. Followed: the five names have no receiver command, with or without a parameter, so they are answered as each other command without a receiver command (command-execution, "Commands that cannot be done now are not sent"). The names that the receiver has a command for stay a bad request. Not changed.
- docs/adr/0065-a-command-that-is-not-possible-carries-a-typed-reason.md - the reason is `BlockReason::NoCommand` with the command name, borrowed when it is static. Followed: the reason has the static name of the list. Not changed.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the driver solves each point as the Apple TV driver did, unless that fits a receiver badly. Followed: the list has the form of the Apple TV driver (`NO_COMMAND_WITH_PARAMETER`). Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - no allocation is added: the map of a command name compares the name with five static names. Not changed.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md - behavior that needs a receiver is checked in `tools/remote-sim` first. Nothing reaches the receiver in this change, so the unit tests are the evidence (design.md, Migration Plan). Not changed.

## Repository-Level ADRs Created

None. The rule is in ADR 0017 and in the living spec command-execution: a command name that the
receiver has no command for sends nothing and is answered OK. This change puts five more names
under that rule.

## Notes

None.
