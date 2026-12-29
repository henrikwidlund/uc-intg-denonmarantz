# Design

## Context

Current State Analysis, measured at commit `61cfe67` (`main`). See proposal.md, Why, for the
motivation.

- `named` (`src/entities/media_player.rs:681`) maps a command name of the remote entity. A name
  that is a command id of the Integration API goes to the integration library with no parameters
  (`:693`). The library refuses a name that needs a parameter, and the answer is a bad request
  (400).
- These command ids of the library need a parameter: `volume`, `repeat`, `shuffle`,
  `select_source`, `select_sound_mode`, `seek`, `play_media`, `join`, `set_group` and
  `group_volume`. The receiver has a command for the first 5. For the last 5, `parse` (`:736`)
  gives `Blocked` with the reason "no command" when the parameter is there: nothing is sent, and
  the answer is OK.
- All command names of the remote entity pass `named`: `send_cmd` (`src/entities/remote.rs:328`),
  each name of `send_cmd_sequence` (`:343`) and the command of a hold, through `named_command`
  (`:391`).
- `send_sequence` returns the first error that the Remote gets, and without one the first error
  that is answered OK (`src/entities/remote.rs:363`). So a name that is answered OK does not hide
  a bad name in the same sequence.
- Tests: `group_and_transfer_commands_send_nothing` (`src/entities/command/tests.rs:281`) expects
  a bad request for `join`, `set_group` and `group_volume` as names, and
  `the_remote_refuses_bad_commands` (`:534`) expects one for `seek` and `play_media`.

## Goals / Non-Goals

**Goals:**

- The five names without a receiver command are answered OK on every path of a command name.
- No allocation is added to the map of a known command name.

**Non-Goals:**

- The commands of the media player entity. A media player command without its parameter stays a
  bad request of the library.
- The five names that the receiver has a command for. They stay a bad request.
- Names in another case (`SEEK`). They are text for the receiver, as before.

## Decisions

1. **`named` has a list of the five names and returns "no command" for them before it asks the
   library.** The list is `NO_COMMAND_WITH_PARAMETER`, as in the Apple TV driver. The reason has
   the static name of the list, so no text is copied.
   - Alternative: map the bad request of the library to "no command" for these names. Rejected:
     the code would depend on the error text of the library.
   - Alternative: answer OK for each name that needs a parameter. Rejected by the owner: a
     button with `volume` and no value is set up wrong, and the error says so.
2. **The list is fixed and has a test for both sides.** The test
   `a_command_name_that_needs_a_parameter_is_blocked_or_a_bad_request` names the five names that
   are answered OK and the five that are a bad request, on the four paths of a name. A new
   command id of the library that needs a parameter is a bad request until it is put in the
   list.

## Risks / Trade-offs

Bounds: none new.

Failure Mode Analysis (the entities and messages the Remote gets):

- [A name that the receiver has a command for is answered OK, and a wrong button stays hidden] →
  the test of Decision 2 expects a bad request for `volume`, `repeat`, `shuffle`,
  `select_source` and `select_sound_mode`.
- [One of the five names is sent to the receiver as text] → `named` returns before the text
  path; the names are command ids of the API, which never take that path. The tests
  `group_and_transfer_commands_send_nothing` and the test of Decision 2 expect `Blocked`.
- [A sequence with one of the five names hides a bad name] → `send_sequence` returns the error
  that is not answered OK first; the sequence cases of test `the_remote_refuses_bad_commands`,
  which do not change.
- [The user does not see why the button does nothing] → the log has the line `The receiver has
  no command for <name>` at debug level, as for `fast_forward`.

## Migration Plan

Nothing to migrate: no stored data changes. Verification target: the unit tests of the command
parse (`src/entities/command/tests.rs`); built with the default features, without them and with
`sensitive-logs`.

No run of `tools/remote-sim` and no Remote test: the change is in the parse of a command name,
and nothing reaches the receiver before or after it.

## Open Questions

None. The owner decided the answer for all five names.
