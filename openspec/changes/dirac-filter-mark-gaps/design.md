# Design

## Context

Current State Analysis, measured at commit `1c40ef0` (`main`):

- The filter mark is `speakers::FilterMark` (`src/entities/speakers.rs:39`), a field of
  `Expected` (`src/device/commands.rs:42`). `Expected::mark_around`
  (`src/device/commands.rs:110`) sets it around an action of the media player or the remote
  entity when `action_marks_filter` (`:717`) says so. Its value `Marked` (`:119`) sets the mark
  again at its drop and calls the function of `Expected::tell_marks` (`:101`). The actor gives
  that function in `into_task` (`src/device/actor/mod.rs:519`): it sends
  `InternalMsg::FilterMarked`, and the actor calls `read_old_filter`
  (`src/device/actor/state.rs:529`).
- Three places call `mark_around`: two in `run_steps` (`src/device/commands.rs:173`, `:178`) and
  one in `action_run` (`:743`).
- The select entity sets the mark in two other places, with `FilterMark::around`
  (`src/entities/speakers.rs:100`), which tells nobody. The speaker preset: in the select arm
  of `run` (`src/device/commands.rs:491`-`492`), before `select_option` checks the option. The
  Dirac Live filter slot: in `select_option` (`src/entities/select.rs:862`), after the option is
  found.
- The input source select (`src/entities/select.rs:856`-`859`) sets no mark. The select arm of
  `run` sends it also while the receiver is off (`src/device/commands.rs:488`). The source
  select of the media player (`Action::SelectSource`) sets the mark after the start
  (`src/device/commands.rs:720`).
- After a single command, the actor calls `read_old_filter` when the command is answered
  (`src/device/actor/command.rs:909`). A command is answered with a timeout at its deadline
  while its send goes on (`answer_by`, `src/device/actor/command.rs:249`). The drop of
  `FilterMark::around` at the end of that send sets the mark once more, after the read was
  planned or done, and nothing plans a new read.
- The first speaker preset report of a connection sets no mark: `changed`
  (`src/device/actor/state.rs:838`-`843`) sets it only when `preset_seen` is true. `preset_seen`
  is cleared at each connect (`src/device/actor/connect.rs:142`). `start_wait`
  (`src/device/actor/mod.rs:328`) is true from the connect until the answers of the start are in
  or their time limit is over (`start_answered`, `src/device/actor/state.rs:160`).
- Test helpers that exist twice: the device information of a receiver with Dirac Live
  (`src/device/command_tests.rs:297`-`302` and `Fake::start_with_dirac`,
  `src/test_support.rs:516`); `answers_filter_off` (`src/device/actor/state_tests.rs:190`) and
  `with_dirac_off` (`src/device/actor/command_tests.rs:783`); `front_left_up`
  (`src/device/actor/state_tests.rs:292`) and `send_cmd`
  (`src/device/actor/command_tests.rs:831`). The block `until_async("a level that is sent", ...)`
  is in `src/device/actor/command_tests.rs` eight times: in the helper `until_a_level_is_sent`
  (`:1129`) and seven more times (`:1172`, `:1213`, `:1283`, `:1515`, `:1619`, `:1667`, `:1759`).

## Goals / Non-Goals

**Goals:**

- No speaker command is sent with a filter of the state that can be old in the three cases of
  the proposal.
- One rule for the three selects that set the mark, in one place, and the same message to the
  actor as for the actions.
- No new query and no new wait, also at the start.

**Non-Goals:**

- A new check in `tools/remote-sim`.
- A change of `FilterMark`, of the 1.5 s wait or of the points of ADR 0062 that this change
  does not name.
- A mark for a command that wakes the receiver without a power on or a source select of the
  driver, for example a quick select (ADR 0062, costs).
- A mark for a source select of the remote entity (the simple commands `INPUT_*` and a text
  that starts with `SI`). It needs a rule of the library for such a text (ADR 0064); ADR 0066
  names it as a cost.
- A change of `config.json`, the entity ids or the simple command names.

## Decisions

1. **The first speaker preset report sets the mark when the start has ended.** The condition in
   `changed` is `self.preset_seen || !self.start_wait`. The read that the report plans
   (`Setting::quiet_changes`) asks the filter and takes the mark away. Alternative: ask `SPPR ?`
   once more at the end of the start. Not taken: one more query for each connection
   ([ADR 0060](../../../docs/adr/0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md)
   says that the start must not get slower), and the report after the start is covered without
   it.
2. **`Expected` gives the mark for a select.** Two methods return the value `Marked` that
   `mark_around` already uses: `mark_select` (always, for a speaker preset and a filter slot)
   and `mark_main_on` (`None` until the start has ended, for a source). `mark_around` builds its
   value with `mark_select`. So every command sets the mark through `Marked`, and `Marked` tells
   the actor. Alternative: move the function of `tell_marks` and the start flag into
   `FilterMark`, so that `FilterMark::around` tells. Not taken: a larger move of code between
   two files for the same result.
3. **`select_option` sets the three marks, after the option is found.** It takes `&Expected`
   in place of `&FilterMark`. The select arm of `run` sets no mark. The source: after
   `find_source`. The filter slot: after `dirac_filter`, not for off. The speaker preset: after
   the option is parsed. `src/device/mod.rs` re-exports `Expected` so that the entity code can
   name it. Alternative: decide in the select arm of `run` with a parsed option. Not taken:
   `select_option` is where the option is parsed, and a second parse would be a second rule.
4. **The source select of the select entity follows point 7 of ADR 0062 as it is**: only after
   the start, also when the main zone is on.
5. **The shared test helpers live where both users can reach them.** `with_dirac_off` and
   `send_cmd` move to `src/device/actor/tests.rs`. `until_a_level_is_sent` gets the count of
   `CVFL UP` lines from before as a parameter; the old callers pass 0, which is the old check
   `>= 1`.
6. **[ADR 0066](../../../docs/adr/0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md)
   records decisions 1 to 4.** They change sentences of ADR 0062 (point 2, point 7 and the "one
   function decides" sentence).

Bounds: none new. No queue, timeout, retry or poll interval is added or changed. The filter
read after a mark keeps its wait of 1.5 s (`RELOAD_DELAY`).

## Risks / Trade-offs

Failure Mode Analysis (receiver commands that change device state):

- [A speaker command right after a source select of the select entity from standby is sent with
  the filter from before the standby] → the select sets the mark before its send; test
  `a_source_select_of_the_select_entity_after_the_start_holds_speaker_settings_back`.
- [A first speaker preset report after the start is taken as no change] → it sets the mark;
  test `the_first_speaker_preset_report_after_the_start_holds_speaker_settings_back`.
- [The first report during the start holds commands back and the start gets slower] → during
  the start no mark is set; `the_first_speaker_preset_report_of_a_connection_holds_no_command_back`
  still passes.
- [A select whose send ends after a timeout answer leaves the mark set with no read planned] →
  `Marked` tells the actor at its drop; the unit test
  `the_selects_that_set_the_filter_mark_tell_when_their_send_has_ended` counts the calls. The
  late send itself has no end-to-end test.
- [A source select sets the mark although the library refuses the source and nothing is sent] →
  the commands of the list are held back until the filter is read again, about 1.5 s and the
  time of the answer. This is the safe side, and the media player does the same.
- [More source selects hold speaker commands back] → after the start, each source select of the
  select entity holds them back for about 1.5 s and the time of the answer, and costs one
  filter query. A receiver in standby may not answer it; the query after its power report
  follows (ADR 0062, point 6).
- [A select of another kind sets a mark by mistake] → `select_option` sets a mark only in the
  three arms; the unit test checks filter off and options that are not valid.
- [A shared test helper drops a check] → each replaced block was the same code; the helper with
  the count 0 checks `> 0`, which is the old `>= 1`.

## Migration Plan

Nothing to migrate. Verification target: unit tests against the fake receiver over HTTP
(`src/device/command_tests.rs`), actor tests against the fake telnet receiver
(`src/device/actor/command_tests.rs`, `state_tests.rs`), the allocation tests; built with the
default features, without them and with `sensitive-logs`. Then `tools/remote-sim` with a real
receiver, in the next combined run: the steps that use the selects and the Dirac Live guard. No
check needs a real Remote.

## Open Questions

None. The owner decided the three fixes and the shared test helpers.
