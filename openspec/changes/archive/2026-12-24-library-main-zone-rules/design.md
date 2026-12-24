# Design

## Context

Current State Analysis, measured at commit `dd89ee1` (`main`):

- `action_marks_filter` (`src/device/commands.rs:737`) decides for the actions of the media
  player and the remote entity. For text it asks the library for a speaker preset select and a
  filter slot select, and the driver function `speakers::turns_main_on`
  (`src/entities/speakers.rs:136`) for a power on (`src/device/commands.rs:745`, `:747`).
- `turns_main_on` finds text that starts with `PWON` or `ZMON`, without white space and in any
  case. Its test is `the_texts_that_can_turn_the_main_zone_on_are_found`
  (`src/entities/speakers.rs:362`).
- A source select as text sets no mark: the test of `action_marks_filter` has
  `simple("INPUT_TV")` (`src/device/commands.rs:1148`) and `raw("SITV")` (`:1162`) in the list
  without a mark. The command table has 22 commands with a source select text, `INPUT_PHONO` to
  `INPUT_HD_RADIO` (`resources/commands.tsv:56`-`77`). `Action::SelectSource` of the media player
  sets the mark after the start (`src/device/commands.rs:740`).
- Text of the user is checked with `changes_speaker_setting` of the library
  (`src/device/commands.rs:839`). The edge cases are pinned by
  `text_of_the_user_is_checked_for_speaker_settings_in_its_edge_cases`
  (`src/device/actor/command_tests.rs:936`).
- The library pin is `7371607` in `Cargo.toml:24` and `tools/remote-sim/Cargo.toml:13`-`14`.
- The library diff `7371607..47e9485` has 2 commits. One source file of the library changes:
  `crates/denon-marantz-proto/src/telnet/speaker.rs` (and the re-export in `telnet/mod.rs`).
  New: `turns_main_zone_on`, `selects_main_source` and the `Command` methods with the same
  names. Changed: the query form of `changes_speaker_setting`; `Command::changes_speaker_setting`
  has an arm for each command, with the same answers. No other type or function that the driver
  uses changes.

## Goals / Non-Goals

**Goals:**

- A source select of the remote entity sets the filter mark, by a rule of the library.
- The driver has no text rule of its own for the filter mark.
- The new query form of the library is in force in the driver and in the test tool.

**Non-Goals:**

- A new check in `tools/remote-sim`.
- A mark for a command that changes the source in another way, for example a quick select
  (ADR 0062, costs).
- A use of `Command::turns_main_zone_on` or `Command::selects_main_source` for the typed
  actions: `Action::On`, `Action::Toggle` and `Action::SelectSource` are named in
  `action_marks_filter` and build no `Command` there.
- A change of `config.json`, the entity ids or the simple command names.

## Decisions

1. **`action_marks_filter` asks both library functions for a text.** A text counts when
   `turns_main_zone_on` or `selects_main_source` is true, after the start. This holds for the
   text of a simple command and for text of the user. The library says to ask both where the
   question is "can this turn the main zone on". Alternative: a driver rule for `SI`. Not taken:
   a second copy of a safety rule (ADR 0064).
2. **The source commands `INPUT_PHONO` to `INPUT_HD_RADIO` are found by their table text**, as
   the speaker preset and filter slot commands are. No list of names is added. A new source
   command of the table gets the mark without a code change.
3. **`turns_main_on` and its test are removed.** The library function finds the same texts, and
   its test has the same cases and two more (`PWON?`, `ZMON ?`).
4. **The new query form needs no driver code.** `PSBSC 8?` joins the refused texts of the edge
   case test, so that the driver test fails when the pin goes back.
5. **[ADR
   0070](../../../docs/adr/0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md)
   records decisions 1 to 4.** It supersedes the query form of ADR 0061, `turns_main_on` in
   `Related` of ADR 0062, the `turns_main_on` sentence of ADR 0064 and the remote entity cost of
   ADR 0066.

Bounds: none new. No queue, timeout, retry or poll interval is added or changed. The filter
read after a mark keeps its wait of 1.5 s (`RELOAD_DELAY`).

## Risks / Trade-offs

Failure Mode Analysis (receiver commands that change device state):

- [A speaker command right after a source select of the remote entity is sent with an old
  filter] → the select sets the mark before its send; test
  `a_source_select_of_the_remote_entity_after_the_start_holds_speaker_settings_back`.
- [A text with a value in front of the `?` changes a speaker setting while a filter is active]
  → the library reads it as a change; `PSBSC 8?` is in the refused list of
  `text_of_the_user_is_checked_for_speaker_settings_in_its_edge_cases`.
- [More commands hold speaker commands back] → after the start, each source command
  (`INPUT_PHONO` to `INPUT_HD_RADIO`) and each text with `SI` holds the commands of the list
  back for about 1.5 s and the time of the answer, and costs one filter query. A sequence with a
  source select and then a speaker command needs a delay of about 2 s. The README says so.
- [The source query `SI?` holds commands back] → the library does not count it; the unit test
  has `SI?` and ` si ? ` in the list without a mark.
- [A source select during the start makes the start slower] → no mark is set before the start
  has ended, as for every command of point 7 of ADR 0062.
- [A step of `tools/remote-sim` sends a query that the new rule reads as a change] → the tool
  asks the same library rule and does not send it while a filter is active; the next receiver
  run shows a step that is skipped for it.
- [The library rule for a power on text differs from the driver rule that it replaces] → the
  test cases of the library are the cases of the removed driver test.

## Migration Plan

Nothing to migrate. Verification target: unit tests (`src/device/commands.rs`), actor tests
against the fake telnet receiver (`src/device/actor/command_tests.rs`); built with the default
features, without them and with `sensitive-logs`. `cargo deny --locked check` and `cargo audit`
for both lock files. Then `tools/remote-sim` with a real receiver, in the next combined run.
No check needs a real Remote.

## Open Questions

None. The owner decided that the library gets the rule and that the driver adds no text rule
of its own (handover of 2026-12-24).
