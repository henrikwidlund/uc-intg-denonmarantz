# Design

## Context

Current State Analysis, measured at commit `b119d46` (`main`, library pin `95465f5`):

- The driver has its own text rules. `changes_speakers(name, value)`
  (`src/speaker_text.rs:33`, with `is_query` at `:67`) tells if a text changes a speaker setting.
  `selects_preset` (`src/entities/speakers.rs:148`) and `selects_filter_slot` (`:158`) tell if a
  text selects a speaker preset or a Dirac Live filter slot. `src/speaker_text.rs` has 225 lines;
  its tests start at line 93.
- Seven places ask `changes_speakers`: the table of the simple commands through
  `table_text_changes_speakers` (`src/speaker_text.rs:82`, used at
  `src/entities/simple_commands.rs:82`), the toggles (`checked_toggle`,
  `src/device/commands.rs:349`), text of the user (`src/device/commands.rs:822`), the switches
  and the numbers (`setting_changes_speakers`, `src/entities/speakers.rs:232`), and in the sim
  `tools/remote-sim/src/subwoofer.rs:117` and `tools/remote-sim/src/restore.rs:1693` and `:3642`.
  `tools/remote-sim/src/checks.rs:8335` asks `table_text_changes_speakers`.
- Two places build a text only to classify it. `checked_toggle` writes the line of the toggle
  command into a `String` (`src/device/commands.rs:345`). `setting_changes_speakers` takes the
  query text of a switch or a number, cuts the `?` and asks the rule with a value such as `ON`.
- One place asks the two select rules: `action_marks_filter` (`src/device/commands.rs:721`).
- The library at `737160782a2103cdfe419ee712ea14419e9b726c` has
  `changes_speaker_setting(line)`, `selects_speaker_preset(line)` and `selects_dirac_slot(line)`
  in `denon_marantz::proto::telnet`, and methods with the same names on `Command`. They need no
  feature and do not allocate. Each takes one command; white space, also a line end, is dropped.

What the four library commits change, read from the diff of every source file under `crates/`:

| Commit | Change | Used by the driver |
|--------|--------|--------------------|
| `774f240` | `if-addrs` 0.15 to 0.16 in the crate `denon-marantz` | Only through the lock files: `if-addrs` 0.16.0 is added, `mdns-sd` keeps 0.15.0 |
| `9fcdc12` | A CI action version | No |
| `a51b3e7` | Comments are wrapped at 100 columns in the heos, proto and main crates (`client.rs`, `lib.rs`, `state.rs`, `worker.rs`, `response.rs`, `channel.rs`, `sound_mode.rs`, `status_page.rs`, `probe.rs`, `query.rs`, `avr.rs`, `error.rs`, `tuner_probe.rs`); one doc link in `error.rs` names `heos::Error::is_busy`; examples | No: no code line changed |
| `7371607` | New `telnet/speaker.rs` with the three functions and the `Command` methods; `SoundSettingValue::changes_speaker_setting` (crate-private); tests | Yes: this change |

The start queries did not change: the table `QUERIES` in `telnet/query.rs` has the same 153
entries in the same order, and only a comment in it was wrapped. So the test helper
`held_start_rig` (`src/device/actor/tests.rs:290`) keeps its hold of `MSQUICK ?` and `MNMEN?`.

## Goals / Non-Goals

**Goals:**

- One rule, in the library, for the three questions. No copy in the driver.
- No text is built only to be classified.
- No command passes the Dirac Live guard that it refuses at `b119d46`.

**Non-Goals:**

- A library twin of `turns_main_on`: the rule stays in the driver.
- A change of the split of the table texts.
- A change of the sim guard `selects_filter` (`tools/remote-sim/src/restore.rs`), which works on
  saved lines with the query table of the library.
- A change of `config.json`, the entity ids or the simple command names.

## Decisions

1. **The driver calls the library rule and removes its own.** `changes_speakers`, `is_query`,
   `selects_preset`, `selects_filter_slot` and their tests are removed. Alternative: keep the
   driver rule and test that both agree. Not taken: two rules for one safety question, and the
   library rule has more tests and a fuzz target.
2. **`src/speaker_text.rs` keeps only the split of a table text.** A table text has one text for
   each brand around ` / `, and a toggle has its values around `/`. The library takes one
   command, so the file splits first and joins the name with each value. The join uses a buffer
   of 48 bytes on the stack (the longest table text has 27 bytes) and the heap for a longer
   text, so no length limit decides the answer. The table is built once.
3. **The toggles, the switches and the numbers ask the typed command.** `checked_toggle` calls
   `Command::changes_speaker_setting` on the command of the toggle and writes no line; its
   `brand` argument is removed. A switch maps to the `SoundSettingValue` that it sets
   (`switch_setting`), a number to the `SoundStep` that it steps (`number_step`); both matches
   name every kind, so a new kind does not compile without an answer. A test compares the typed
   answer of each kind with the answer of the text rule for the query name of the setting, which
   is what the driver asked at `b119d46`. Alternative: join the query name and the value in a
   stack buffer. Not taken: it keeps the text round trip.
4. **Text of the user is passed to the library as it is.** One text is one command: the library
   refuses a text with a control character when it writes the line, so a text with a line end is
   never sent.
5. **The preset rule of the library is taken as it is (AC3532, AC3542).** Only `SPPR ?` is a
   query.

Where the library rule and the driver rule of `b119d46` differ:

| Id | Rule | Text | Driver at `b119d46` | Library | Effect |
|----|------|------|---------------------|---------|--------|
| AC3542 | Preset select | `SPPR 2?`, `SPPR ??`, `SPPR ?1` (a `?` with more text) | No select | Select | Stricter: the filter mark is set |
| AC3542 | Preset select | `SP PR 1`, `S PPR2` (white space inside the name) | No select | Select | Stricter: the filter mark is set |
| - | Preset select | `SPPR`, `SPPR 1/2`, `SPPR 3` | Select | Select | None |
| - | Speaker setting | every text | - | - | None: both rules have the same starts, the same query form and the same exceptions (`CVTTR`, `CVSWON`, `CVZRL`, `PSSWR` only with `OFF`) |
| - | Filter slot select | every text | - | - | None: the same rule |
| AC3543 | Toggle of a speaker setting | a toggle command that has no line | `InvalidCommand` before the Dirac Live check | The Dirac Live reason first, else `InvalidCommand` at the send | None today: every toggle command has a line. Nothing is sent in both cases |

Every text that the driver rule counts as a preset select, the library rule counts too: the
driver rule needs a text that starts with `SPPR` after a trim and does not end with `?`, and the
library rule refuses only a text whose rest is exactly `?`. So no difference lets a command
through that is refused today.

Other findings:

- AC3544: `switch_setting` and `number_step` are a second list next to `switch::set` and
  `number::command`. The test of decision 3 guards it.
- AC3545: the lock files have two versions of `if-addrs` (0.15.0 for `mdns-sd`, 0.16.0 for the
  library). `deny.toml` warns for it and does not fail.
- AC3546, AC3549: ADR 0062 says in point 1 "text of the user that starts with `SPPR` and is not
  a query". With this change "a query" is only `SPPR ?`. The sentence still fits. ADR 0061 names
  `changes_speakers` in `src/speaker_text.rs` and ADR 0062 names `selects_filter_slot` as the
  place of the rule; both functions are removed. Decided:
  [ADR 0064](../../../docs/adr/0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md)
  records that the library owns the rule and that only `SPPR ?` is a query.
- AC3547: the open change `more-switches-and-numbers` names `speakers::selects_filter_slot` in
  its `design.md` and the pin `95465f5` in its `adr.md`. They describe the code at its own
  commit and are not edited here. Decided: the other change stays as written.
- AC3550: the text rules of the driver had tests for the edge cases of text of the user; these
  went away with the rules. Decided: one driver test pins eight texts, see the risks.
- AC3551: the scenario with `SPPR 2?` has a unit test
  (`the_actions_that_make_the_filter_of_the_state_old_are_found`) and no end-to-end test of its
  own. Decided: the unit test is enough.

Bounds: the join buffer of decision 2 has 48 bytes; a longer text is joined on the heap. No
queue, timeout, retry or poll interval is added or changed.

## Risks / Trade-offs

Failure Mode Analysis (receiver commands that change device state):

- [The library rule lets a speaker command through that the driver rule refused] → the rules
  were compared arm by arm (table above); the table test
  `every_command_that_changes_a_speaker_setting_is_checked` pins the count of checked commands
  for each setting, and the switch and number test pins the list of kinds.
- [A later library version narrows its rule] → the pin is an exact commit; the two tests above
  fail on a bump that changes an answer for the table, a switch or a number. The library says
  that a change of its list needs the approval of its maintainers. The library diff is read at
  each bump (ADR 0064).
- [A later library version changes its answer for text of the user] → the end-to-end test
  `text_of_the_user_is_checked_for_speaker_settings_in_its_edge_cases`
  (`src/device/actor/command_tests.rs`) sends eight texts with an active filter: `PSSWR OFF?`,
  `cvsw off`, `CVZRL ?` and `CVFL 50?` must be refused; `CVFL ?`, `PSSWL2 ?`, `CVSW ON` and
  `CVTTR UP` must be sent.
- [`switch_setting` or `number_step` names another setting than the one the entity sends] → the
  test compares each kind with the text rule for the query name of the setting.
- [A table text is longer than the join buffer] → it is joined on the heap; the answer is the
  same.
- [Text of the user with several commands] → the library refuses a text with a line end, so
  nothing is sent.
- [More texts set the filter mark] → after `SPPR 2?` the speaker commands are refused until the
  receiver answers a new filter query, about 1.5 s and the time of the answer, as after
  `SPPR 2`.

## Migration Plan

Nothing to migrate. Verification target: unit tests (the table split and the join, the typed
rule of the switches and the numbers, the actions that set the filter mark with `SPPR 2?`), the
end-to-end tests with `TestDriver` that cover the Dirac Live guard, the allocation tests, and
the tests of `tools/remote-sim`; built with the default features, without them and with
`sensitive-logs`. Then `tools/remote-sim` with a real receiver, in the next combined run: the
steps that use the guard (`simple_commands`, the set back). No check needs a real Remote.

## Open Questions

None. The owner decided AC3546 and AC3549 (ADR 0064), AC3547 (the artifacts of
`more-switches-and-numbers` stay as they are), AC3550 (one driver test) and AC3551 (the unit
test is enough).
