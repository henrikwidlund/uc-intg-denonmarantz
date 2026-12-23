# ADR 0064 — The receiver library decides which command changes a speaker setting

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0061 and ADR 0062     |
| **Supersedes** | [ADR 0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md), only the place of the rule: `changes_speakers` in `src/speaker_text.rs`, in the sentence "One function decides which text changes a speaker setting" and in `Related`. [ADR 0062](0062-when-the-selected-dirac-live-filter-counts-as-not-known.md), only the place of the rule: `selects_filter_slot` in `Related` |
| **Date**       | 2026-12-23                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `library-speaker-rules`; [ADR 0032](0032-libraries-are-pinned-to-git-revisions.md); [ADR 0035](0035-device-tests-protect-the-receiver-and-the-room.md); `denon_marantz::proto::telnet` (`changes_speaker_setting`, `selects_speaker_preset`, `selects_dirac_slot`), `src/speaker_text.rs` (`table_text_changes_speakers`), `src/entities/speakers.rs` (`turns_main_on`), `src/device/commands.rs` (`action_marks_filter`), `src/device/actor/command_tests.rs` (`text_of_the_user_is_checked_for_speaker_settings_in_its_edge_cases`) |

## Context

The driver sends no command that changes a speaker setting while a Dirac Live filter is active
or not known (ADR 0061, ADR 0062). For this it must know three things about a command: does it
change a speaker setting, does it select a speaker preset, and does it select a Dirac Live
filter slot.

ADR 0061 names the driver function `changes_speakers` as the one place of the first rule. ADR
0062 names the driver function `selects_filter_slot` for the third. The receiver library got the
same three rules in commit `7371607`, with tests and a fuzz target. Two copies of a safety rule
can drift apart: one copy gets a new command and the other does not.

## Decision

**The receiver library owns the rule that says which command changes a speaker setting, selects
a speaker preset or selects a Dirac Live filter slot. The driver has no copy.**

- For a text, the driver calls `changes_speaker_setting`, `selects_speaker_preset` and
  `selects_dirac_slot` of `denon_marantz::proto::telnet`.
- For a typed command (a toggle, a switch, a number), the driver calls
  `Command::changes_speaker_setting`. It builds no command line only to classify it.
- The driver keeps two rules of its own. `table_text_changes_speakers` splits a text of the
  command table into its commands and asks the library for each one. `turns_main_on` tells which
  text can turn the main zone on; the library has no such rule.
- `tools/remote-sim` asks `changes_speaker_setting` of the library too. Its own rule for a line
  that selects a filter (`selects_filter`) stays.

This replaces the driver functions `changes_speakers` (ADR 0061) and `selects_filter_slot`
(ADR 0062) as the place of the rule. The decisions of ADR 0061 and ADR 0062 stay in force: the
list of the speaker settings, the query form, the points that set the filter mark, the answer
and the rules for the test tools.

**For a speaker preset, only the bare query `SPPR ?` is a query.** White space and the case of
the letters do not count. Every other text that starts with `SPPR` counts as a select, also with
a `?` after a value: `SPPR 2?` sets the filter mark of ADR 0062, point 1.

**A bump of the library pin can change the list of the commands that are held back.** So two
things are done:

- The diff of the library is read at each bump of the pin, for a change of these three rules. A
  comment at the pin in `Cargo.toml` says so.
- A driver test sends text of the user through the driver to a fake receiver with an active
  filter, and pins the text forms that are easy to get wrong
  (`text_of_the_user_is_checked_for_speaker_settings_in_its_edge_cases`): `PSSWR OFF?`,
  `cvsw off`, `CVZRL ?` and `CVFL 50?` are refused; `CVFL ?`, `PSSWL2 ?`, `CVSW ON` and
  `CVTTR UP` are sent.

Alternatives considered:

- **Keep the driver rule and test that it agrees with the library.** Rejected: two rules for one
  safety question, and the library rule has more tests and a fuzz target.
- **Keep the driver rule only.** Rejected: other programs that use the library need the same
  rule, and the library is where a new receiver command is added first.

## Consequences

**Positive**

- One rule for the driver, the test tool and other users of the library.
- A new receiver command gets its answer where the command is added.
- A typed command is classified without a text, so the toggles allocate no `String` for it.

**Negative / costs**

- The safety list is not in this repo. A reader must open the library to see it, and a pin bump
  needs a read of the library diff.
- The driver tests pin only some texts. A change of the library rule for a text that no driver
  test names is found only by the read of the diff.
- `SPPR 2?` and text with white space inside `SPPR` set the filter mark. The commands of the
  list of ADR 0061 are then held back until the filter is read again, as after `SPPR 2`.
