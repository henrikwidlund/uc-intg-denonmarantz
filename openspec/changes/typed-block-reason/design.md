# Design

## Context

Current State Analysis, measured at commit `503f59c` (`main`):

- A command that is not possible is `ServiceError::Blocked(String)` (`src/errors.rs:54`). Its
  `Display` is `Not possible: ` and the text, written through `RemoteError` (`:53`); its `Debug`
  is `Blocked(` and the text (`:68`). `answers_ok` has it on the OK side (`:100`), so the
  handlers answer OK (`src/driver/handlers.rs:153`) and the text never reaches the Remote.
- 13 places outside the tests build the error:

  | Place | Text | Kind of text |
  |-------|------|--------------|
  | `src/entities/media_player.rs:604` (`no_command`) | `The receiver has no command for <name>` | `format!` with a command name |
  | `src/entities/speakers.rs:195` (`check`) | `FILTER_ACTIVE` (`:30`) | fixed, copied into a `String` |
  | `src/entities/speakers.rs:197` (`check`) | `FILTER_NOT_KNOWN` (`:34`) | fixed, copied |
  | `src/entities/switch.rs:216` | `The state of the switch is not known` | fixed, copied |
  | `src/entities/number.rs:276` | `STEP_NEEDS_VALUE` (`:253`) | fixed, copied |
  | `src/device/commands.rs:549` (`no_option`) | `No option to select` | fixed, copied |
  | `src/device/commands.rs:840` | `Repeat and shuffle work only while HEOS plays` | fixed, copied |
  | `src/entities/select.rs:828` (`unknown_option`) | `Unknown option: <option>` | `format!` with text of the Remote |
  | `src/entities/number.rs:325` (`refused`) | the text of the library error | data |
  | `src/errors.rs:177` | the text of the library error | data |
  | `src/errors.rs:198`, `:200` | the text of the HEOS error | data |
  | `src/errors.rs:149` | the text of `CommandError::Conflict` | data |

- `no_command` is called from `named` (`src/entities/media_player.rs:692`), `parse` (`:793`),
  `simple` (`:841`) and `entities::no_command` (`src/entities/mod.rs:427`), which the parse of
  the switch, number, select and remote entity calls with a `&'static str`. In `parse` the name
  is the `Cow<'static, str>` of `MediaPlayerCommand::name`. In `named` and `simple` the name is
  one of `send_cmd`, `send_cmd_sequence` and `stop_send` (`simple_text`, `:811`).
- Two places log the error. The device actor: `sent` (`src/device/actor/command.rs:560`) writes
  `[<receiver>] <command> ignored: <reason>` at the level of `blocked_level(&reason)` (`:549`),
  which is info when `speakers::is_reason` (`src/entities/speakers.rs:38`) finds one of the two
  filter texts, else debug. The command parse: `log_refused`
  (`src/entities/command/mod.rs:178`) writes `<command> for <entity> ignored: <reason>` at
  debug.
- The Dirac Live check (`speakers::check`, `src/entities/speakers.rs:192`) is called from
  `switch::command`, `number::command` and `src/device/commands.rs` (`checked_toggle`,
  `simple_run`, `action_run`). Each call needs the receiver (`Avr`) or its state, so it runs in
  the device actor. The command parse has no receiver: it never gives a filter reason.
- The two filter constants are named on 49 lines of 5 files under `src/`, most of them asserts
  of tests. 11 more asserts of tests build a `Blocked` error from a text.
- `tools/remote-sim/src/checks.rs:12832` (`refused_codes_match_the_driver_source`) reads the
  source text of `src/errors.rs` (the arm of `NotSupported` in the conversion to `CommandError`,
  and the arm `Self::Blocked(_) | Self::NotConnected | Self::ServiceUnavailable(_) |
  Self::Timeout` of `answers_ok`) and of `src/driver/handlers.rs`.
- The living spec says in the scenario "A blocked command"
  (`openspec/specs/command-execution/spec.md:167`) that the log line has `Not possible: The
  state of the switch is not known`. The log line has `ignored: The state of the switch is not
  known`: `Not possible: ` is only in the `Display` of the error, which no log line of a blocked
  command uses.

## Goals / Non-Goals

**Goals:**

- The level of the log line of a blocked command comes from a type.
- A refused button press builds no `String` for a reason without data.
- No change that a user sees: the answers, the log words, the texts and the levels stay.

**Non-Goals:**

- A change of the 501 and 400 texts (`not_supported`, `unknown_command`, `invalid_param`): they
  stay `String` (AC3559).
- A change of `is_refusal`, `answers_ok` or the handlers.
- A change of entity ids, `config.json` or simple command names.

## Decisions

1. **The reason is a typed payload of `Blocked` (AC3552).** `ServiceError::Blocked(BlockReason)`.
   Alternative: the shape of the Apple TV driver, a `Refusal` around the result of the parse.
   Not taken: there the case comes only from the parse. Here most reasons, and both Dirac Live
   reasons, come from the device actor, and the handler answers before the actor runs.
2. **The type is named `BlockReason` (AC3553).** `ServiceError::is_refusal` already covers
   `NotSupported`, `BadRequest`, `NotFound` and `Blocked`, so `Refusal` would name more than the
   type holds.
3. **Five variants (AC3554).** `NoCommand(Cow<'static, str>)`, `FilterActive`, `FilterNotKnown`,
   `State(&'static str)` for a fixed text of the driver, `Text(String)` for a text with data.
   The four fixed texts of the table above are `State`. `unknown_option`, the library and HEOS
   conversions, `number::refused` and `CommandError::Conflict` are `Text`.
4. **The constants and the compare are removed (AC3555).** `FILTER_ACTIVE`, `FILTER_NOT_KNOWN`,
   `speakers::is_reason` and `blocked_level` are removed. The two filter texts are in the
   `Display` of `BlockReason` only.
5. **One function gives the level: `BlockReason::level`.** A full match with no `_` arm. `sent`
   and `log_refused` both call it. For `log_refused` the level stays debug for every reason that
   the parse can give (see the table below).
6. **`Display` of `BlockReason` writes the raw text with `write_str` and `write!`.** The
   `Display` and the `Debug` of `ServiceError`, `sent` and `log_refused` write it through
   `RemoteError`, which cuts and escapes it as before, without a `String`. `Debug` of
   `BlockReason` writes the name of the variant and the text through `RemoteError`, so it is safe
   in a log line too. The conversion to `CommandError::Conflict` writes the reason through
   `RemoteError` into a `String`; for a short clean text this is the text itself, as `error_text`
   gave it.
7. **The command name is borrowed.** `media_player::no_command` takes
   `impl Into<Cow<'static, str>>`. `parse` passes a copy of its `Cow` (borrowed for every command
   that reaches this point: a hold and a simple command return earlier).
   `SimpleText::RemoteCommand` carries the name: `simple_text` looks the text up in
   `IntgRemoteCommand::VARIANTS` and borrows it. If the list does not have the text in this
   form, the name is copied; a test checks that the three names are borrowed.
   `entities::no_command` takes a `&'static str`; all four callers have one.
8. **`ServiceError` derives `EnumIter` under test, so `BlockReason` has a `Default` under test**
   (`FilterActive`). It is not built outside the tests.
9. **Two allocation tests with the exact count 0 (AC3558)** in `src/entities/alloc_tests.rs`:
   the parse of `fast_forward` of the media player through `Command::from_entity`, which is what
   the handler runs, and `speakers::check` with the rule `Filter` and the state `PSDIRAC 2`. The
   log line is not in the measured code: a test has no logger, and with a logger it is written
   without a `String`.
10. **The spec text is fixed, the code is not (AC3556).** The scenario "A blocked command" gets
    `ignored: `. The sentence of the same requirement that names `Not possible: ` is changed
    too, so that the requirement and its scenario agree. No other scenario of the living specs
    names `Not possible: `.
11. **ADR 0065 records the decision (AC3557).**

The level of each reason, before and after:

| Reason | Comes from | Level at `503f59c` | Level after |
|--------|------------|--------------------|-------------|
| `NoCommand` | parse (`log_refused`); device actor for a name inside `send_cmd` or a sequence (`named`) | debug; debug | debug; debug |
| `FilterActive`, `FilterNotKnown` | device actor only | info | info |
| `State` (4 texts) | device actor only | debug | debug |
| `Text` from `unknown_option`, `number::refused`, a library or HEOS error | device actor only | debug | debug |
| `Text` from `CommandError::Conflict` | parse, if the integration library refuses a command with a conflict; it does not today | debug | debug |

## Risks / Trade-offs

Failure Mode Analysis (the log output and the answers that the Remote gets):

- [A text changes by one character, and a user or the test tool that looks for it in the log does not find it] → `each_reason_writes_its_text` pins the texts that `BlockReason` writes itself, and the two Dirac Live texts are compared with `README.md`.
- [A filter reason is logged at debug, and the user does not find why a speaker command did nothing] → `only_a_dirac_live_reason_is_logged_at_info`; `level` has no `_` arm.
- [A reason with the text of a filter reason but another variant is logged at debug] → by design: the type decides. `speakers::check` is the only place that builds the two variants.
- [A test compares two errors with the same text and different variants and fails] → the tests name the variant that the code builds; found at the first test run.
- [The answer to the Remote changes] → `answers_ok`, `is_refusal` and the handlers are not changed; `command_errors_keep_their_kind_and_a_short_text` checks the 409 text.
- [The sim test that reads the source of `src/errors.rs` fails] → the two arms that it reads keep their form; the test runs in the verification.
- [Text of the Remote in `Text` reaches a log line with a line break] → every write goes through `RemoteError`; `a_reason_with_data_is_short_and_on_one_line` and the two tests of the `Display` and `Debug` texts of `ServiceError`.

Bounds: none new. No queue, timeout, retry or poll interval changes.

## Migration Plan

No migration: no stored data and no message changes.

Verification target: unit tests and the end-to-end tests of the driver that already cover the
blocked commands, built with the default features; the sim test
`refused_codes_match_the_driver_source`. One `tools/remote-sim` run with a real receiver in the
next combined run (a command under an active Dirac Live filter). Nothing needs a real Remote.

## Open Questions

None.
